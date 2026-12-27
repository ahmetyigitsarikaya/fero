//! Session switching, project list merging, history loading, and workspace events.

import type { DaemonEvent, ProjectEntry } from "../../lib/protocol";
import {
  createDefaultBrainMemoryStatus,
  createDefaultBrowserSandboxState,
  createDefaultInteractionState,
  createDefaultSwarmConfig,
  createDefaultVoiceState,
  nextEntryId,
} from "../defaults";
import type { FeroWorkbenchState } from "../types";

export function beginProjectSwitch(
  state: FeroWorkbenchState,
  project: ProjectEntry,
): FeroWorkbenchState {
  return {
    ...state,
    connectionEpoch: state.connectionEpoch + 1,
    connectionState: "connecting",
    activeProjectId: project.id,
    activeProject: project,
    health: null,
    modelOptions: [],
    providerPresets: [],
    thinkLevel: "off",
    lastTelemetry: null,
    contextTelemetry: null,
    contextProfile: "balanced",
    sessions: [],
    activeSessionId: null,
    agentState: "idle",
    tokensUsed: 0,
    stream: [],
    pendingInputs: [],
    snapshots: [],
    worktrees: [],
    swarmTasks: [],
    swarmConfig: createDefaultSwarmConfig(),
    modelPool: [],
    agentProfiles: [],
    subagentRuns: [],
    selectedSubagentId: null,
    subagentInspect: null,
    subagentLive: {},
    blackboardFeed: [],
    capabilities: [],
    mcpServers: [],
    automations: [],
    fileTree: [],
    openFile: null,
    liveCodeStream: null,
    fullConfig: null,
    permissionRules: [],
    doctorReport: null,
    terminalTasks: [],
    selectedTerminalTaskId: null,
    terminalOutputs: {},
    taskChecklist: [],
    activePlan: null,
    verificationGate: null,
    loopBreakerNotice: null,
    completionNudge: null,
    loopExitReason: null,
    taskTimer: null,
    swarmWaves: [],
    brainMemory: createDefaultBrainMemoryStatus(),
    browser: createDefaultBrowserSandboxState(),
    voice: createDefaultVoiceState(),
    interaction: createDefaultInteractionState(),
    errorBanner: null,
  };
}

/**
 * Refresh the project list WITHOUT ever jumping `activeProjectId` to `projects[0]`
 * when `activeProjectId` is already pinned and still present in the registry.
 */
export function mergeProjectList(
  state: FeroWorkbenchState,
  projects: ProjectEntry[],
): FeroWorkbenchState {
  if (!state.activeProjectId) {
    return { ...state, projects };
  }
  const pinned = projects.find((p) => p.id === state.activeProjectId) ?? null;
  if (pinned) {
    return {
      ...state,
      projects,
      activeProjectId: pinned.id,
      activeProject: pinned,
    };
  }
  // Pinned project was removed from the registry
  return {
    ...state,
    projects,
    activeProjectId: null,
    activeProject: null,
  };
}

export function applySessionDaemonEvent(
  state: FeroWorkbenchState,
  event: DaemonEvent,
): FeroWorkbenchState | null {
  switch (event.type) {
    case "session_created":
      return {
        ...state,
        activeSessionId: event.session_id,
        profile: event.profile,
        activePlan: null,
        verificationGate: null,
        loopBreakerNotice: null,
        completionNudge: null,
        taskTimer: null,
        swarmWaves: [],
      };


    case "snapshot_created":
      return {
        ...state,
        snapshots: [
          {
            id: event.snapshot_id,
            label: event.label,
            git_ref: event.git_ref ?? null,
            created_at: new Date().toISOString(),
          },
          ...state.snapshots,
        ],
      };


    case "capability_index_updated":
      return {
        ...state,
        health: state.health
          ? {
              ...state.health,
              capabilities: {
                total: event.total,
                skills: event.skills,
                python_tools: event.python_tools,
                mcp_tools: event.mcp_tools,
                slash_commands: event.slash_commands,
                automations: event.automations,
              },
            }
          : null,
      };


    case "automation_triggered":
      return {
        ...state,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("notice"),
            kind: "notice",
            level: "info",
            text: `Automation "${event.automation}" triggered (${event.trigger}).`,
          },
        ],
      };


    case "budget_warning":
      return {
        ...state,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("notice"),
            kind: "notice",
            level: "warn",
            text: `Automation "${event.automation}" paused (${event.used_today}/${event.budget} tokens).`,
          },
        ],
      };


    case "log_entry":
      return {
        ...state,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("notice"),
            kind: "notice",
            level: event.level,
            text: event.message,
          },
        ],
      };

    default:
      return null;
  }
}
