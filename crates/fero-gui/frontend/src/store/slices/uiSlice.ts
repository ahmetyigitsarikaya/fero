//! UI preferences, right drawer state, and managed terminal task reducers.

import type {
  ConfigUpdatePatch,
  ConfigUpdateResponse,
  DaemonEvent,
  DoctorReport,
  FeroFullConfig,
  PermissionRule,
  PermissionRuleDeleteResponse,
  PermissionRulesListResponse,
  ResetBreakerResponse,
  TerminalListResponse,
  TerminalOutputLine,
  TerminalOutputResponse,
  TerminalStopResponse,
  TerminalTaskInfo,
  UiPreferences,
} from "../../lib/protocol";
import type { FeroRpcClient } from "../../lib/rpcClient";
import { saveUiPrefs } from "../defaults";
import { MAX_TERMINAL_OUTPUT_LINES, type FeroWorkbenchState, type RightDrawerTab } from "../types";

export function setUiPrefs(
  state: FeroWorkbenchState,
  patch: Partial<UiPreferences>,
): FeroWorkbenchState {
  const nextPrefs: UiPreferences = { ...state.uiPrefs, ...patch };
  saveUiPrefs(nextPrefs);
  return {
    ...state,
    uiPrefs: nextPrefs,
    followAiEdits: nextPrefs.followAiEdits,
  };
}

export async function refreshFullConfig(
  client: FeroRpcClient,
): Promise<{ config: FeroFullConfig; rules: PermissionRule[] }> {
  const [config, rulesRes] = await Promise.all([
    client.call<FeroFullConfig>("config.get"),
    client
      .call<PermissionRulesListResponse>("permissions.rules.list")
      .catch(() => null),
  ]);
  const rules = rulesRes?.rules ?? config.permissions?.allow_always_rules ?? [];
  return { config, rules };
}

export async function updateFullConfig(
  client: FeroRpcClient,
  patch: ConfigUpdatePatch,
): Promise<ConfigUpdateResponse> {
  return client.call<ConfigUpdateResponse>(
    "config.update",
    patch as unknown as Record<string, unknown>,
  );
}

export async function addPermissionRule(
  client: FeroRpcClient,
  action: string,
  target: string,
): Promise<PermissionRule[]> {
  const res = await client.call<PermissionRulesListResponse>(
    "permissions.rules.add",
    { action, target },
  );
  return res.rules ?? [];
}

export async function deletePermissionRule(
  client: FeroRpcClient,
  action: string,
  target: string,
): Promise<PermissionRuleDeleteResponse> {
  return client.call<PermissionRuleDeleteResponse>("permissions.rules.delete", {
    action,
    target,
  });
}

export async function resetModelBreaker(
  client: FeroRpcClient,
  provider: string,
  model?: string,
): Promise<ResetBreakerResponse> {
  return client.call<ResetBreakerResponse>("swarm.pool.reset_breaker", {
    provider,
    ...(model ? { model } : {}),
  });
}

export async function runDoctorCheck(
  client: FeroRpcClient,
): Promise<DoctorReport> {
  return client.call<DoctorReport>("daemon.doctor", {}, 30_000);
}

export function openRightDrawer(
  state: FeroWorkbenchState,
  tab?: RightDrawerTab,
): FeroWorkbenchState {
  return {
    ...state,
    rightDrawerOpen: true,
    rightDrawerTab: tab ?? state.rightDrawerTab,
  };
}

export function closeRightDrawer(
  state: FeroWorkbenchState,
): FeroWorkbenchState {
  return {
    ...state,
    rightDrawerOpen: false,
    rightDrawerMaximized: false,
  };
}

export function toggleRightDrawer(
  state: FeroWorkbenchState,
): FeroWorkbenchState {
  return state.rightDrawerOpen
    ? closeRightDrawer(state)
    : openRightDrawer(state);
}

export function applyTerminalTasks(
  state: FeroWorkbenchState,
  tasks: TerminalTaskInfo[],
): FeroWorkbenchState {
  const selectedExists =
    state.selectedTerminalTaskId !== null &&
    tasks.some((t) => t.task_id === state.selectedTerminalTaskId);
  return {
    ...state,
    terminalTasks: tasks,
    selectedTerminalTaskId: selectedExists
      ? state.selectedTerminalTaskId
      : tasks[0]?.task_id ?? null,
  };
}

export function applyTerminalOutput(
  state: FeroWorkbenchState,
  taskId: string,
  lines: TerminalOutputLine[],
  task?: TerminalTaskInfo,
): FeroWorkbenchState {
  const bounded =
    lines.length > MAX_TERMINAL_OUTPUT_LINES
      ? lines.slice(lines.length - MAX_TERMINAL_OUTPUT_LINES)
      : lines;
  const nextTasks = task
    ? state.terminalTasks.some((t) => t.task_id === task.task_id)
      ? state.terminalTasks.map((t) => (t.task_id === task.task_id ? task : t))
      : [task, ...state.terminalTasks]
    : state.terminalTasks;
  return {
    ...state,
    terminalTasks: nextTasks,
    selectedTerminalTaskId: taskId,
    terminalOutputs: {
      ...state.terminalOutputs,
      [taskId]: bounded,
    },
  };
}

export async function refreshTerminalTasks(
  client: FeroRpcClient,
  sessionId?: string | null,
  activeOnly = false,
): Promise<TerminalTaskInfo[]> {
  const res = await client.call<TerminalListResponse>("terminal.list", {
    ...(sessionId ? { session_id: sessionId } : {}),
    ...(activeOnly ? { active_only: true } : {}),
  });
  return res.tasks ?? [];
}

export async function selectTerminalTask(
  client: FeroRpcClient,
  taskId: string,
  fromLine?: number,
  limit = MAX_TERMINAL_OUTPUT_LINES,
): Promise<TerminalOutputResponse> {
  return client.call<TerminalOutputResponse>("terminal.output", {
    task_id: taskId,
    ...(fromLine !== undefined ? { from_line: fromLine } : {}),
    limit,
  });
}

export async function stopTerminalTask(
  client: FeroRpcClient,
  taskId: string,
): Promise<TerminalStopResponse> {
  return client.call<TerminalStopResponse>("terminal.stop", {
    task_id: taskId,
  });
}

/** Replay a historical `session.history` envelope, merging optional `metadata` onto assistant messages. */

export function applyUiDaemonEvent(
  state: FeroWorkbenchState,
  event: DaemonEvent,
): FeroWorkbenchState | null {
  switch (event.type) {
    case "terminal_task_started": {
      const existingIdx = state.terminalTasks.findIndex(
        (t) => t.task_id === event.task.task_id,
      );
      const nextTasks =
        existingIdx >= 0
          ? state.terminalTasks.map((t, i) => (i === existingIdx ? event.task : t))
          : [event.task, ...state.terminalTasks].slice(0, 100);
      return {
        ...state,
        terminalTasks: nextTasks,
        selectedTerminalTaskId: state.selectedTerminalTaskId ?? event.task.task_id,
      };
    }


    case "terminal_output_delta": {
      const existing = state.terminalOutputs[event.task_id] ?? [];
      const incoming: TerminalOutputLine[] = event.lines.map((text, idx) => ({
        line_number: event.start_line + idx,
        stream: event.stream,
        text,
      }));
      const mergedMap = new Map<number, TerminalOutputLine>();
      for (const line of existing) {
        mergedMap.set(line.line_number, line);
      }
      for (const line of incoming) {
        mergedMap.set(line.line_number, line);
      }
      const sorted = Array.from(mergedMap.values()).sort(
        (a, b) => a.line_number - b.line_number,
      );
      const bounded =
        sorted.length > MAX_TERMINAL_OUTPUT_LINES
          ? sorted.slice(sorted.length - MAX_TERMINAL_OUTPUT_LINES)
          : sorted;
      const maxLine =
        bounded.length > 0 ? bounded[bounded.length - 1].line_number : 0;
      const nextTasks = state.terminalTasks.map((t) =>
        t.task_id === event.task_id
          ? { ...t, line_count: Math.max(t.line_count, maxLine) }
          : t,
      );
      return {
        ...state,
        terminalTasks: nextTasks,
        terminalOutputs: {
          ...state.terminalOutputs,
          [event.task_id]: bounded,
        },
      };
    }


    case "terminal_task_finished": {
      const now = new Date().toISOString();
      const nextTasks = state.terminalTasks.map((t) =>
        t.task_id === event.task_id
          ? {
              ...t,
              status: event.status,
              exit_code: event.exit_code ?? t.exit_code ?? null,
              duration_ms: event.duration_ms,
              ended_at: t.ended_at ?? now,
            }
          : t,
      );
      return {
        ...state,
        terminalTasks: nextTasks,
      };
    }


    default:
      return null;
  }
}
