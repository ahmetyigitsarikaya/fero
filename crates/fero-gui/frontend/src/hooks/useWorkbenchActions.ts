//! Project, session, prompt, terminal, MCP, checkpoint, and drawer callbacks.

import { useCallback, type Dispatch, type MutableRefObject, type SetStateAction } from "react";
import type {
  CapabilityDescriptor,
  LogsExportResponse,
  LogsTailResponse,
  McpStatusResponse,
  ProjectEntry,
} from "../lib/protocol";
import type {
  CheckpointDiffEntry,
  CheckpointRestoreResult,
  FeroRpcClient,
  TurnCheckpointSummary,
} from "../lib/rpcClient";
import * as tauriBridge from "../lib/tauriBridge";
import {
  applyTerminalOutput,
  applyTerminalTasks,
  closeRightDrawer,
  mergeProjectList,
  openRightDrawer,
  refreshTerminalTasks,
  selectTerminalTask,
  stopTerminalTask,
  type FeroWorkbenchState,
} from "../store/useFeroStore";
import type { ApprovalResponseOptions } from "../components/ChatPanel";

export interface UseWorkbenchActionsParams {
  rpcRef: MutableRefObject<FeroRpcClient | null>;
  epochRef: MutableRefObject<number>;
  activeProjectRootRef: MutableRefObject<string | null>;
  activeSessionIdRef: MutableRefObject<string | null>;
  state: FeroWorkbenchState;
  setState: Dispatch<SetStateAction<FeroWorkbenchState>>;
  setPreviewRevision: Dispatch<SetStateAction<number>>;
  selectProject: (project: ProjectEntry) => Promise<void>;
  hydrateFromDaemon: (client: FeroRpcClient, epoch: number, projectRoot: string, preferredSession?: string | null) => Promise<void>;
  refreshFileTree: (projectRoot: string, epoch: number) => Promise<void>;
}

export function useWorkbenchActions({
  rpcRef,
  epochRef,
  activeProjectRootRef,
  activeSessionIdRef,
  state,
  setState,
  setPreviewRevision,
  selectProject,
  hydrateFromDaemon,
  refreshFileTree,
}: UseWorkbenchActionsParams) {
  const handleRespondApproval = useCallback(
    async (requestId: string, opts: ApprovalResponseOptions) => {
      if (!rpcRef.current) return;
      try {
        await rpcRef.current.call("input.respond", {
          request_id: requestId,
          approved: opts.approved,
          remember_for_session: !!opts.rememberForSession,
          remember_always: !!opts.rememberAlways,
          ...(opts.reason ? { reason: opts.reason } : {}),
        });
      } catch (err) {
        setState((prev) => ({
          ...prev,
          errorBanner: err instanceof Error ? err.message : String(err),
        }));
      }
    },
    [],
  );



  const handleAddProject = async (seed = true) => {
    const picked = await tauriBridge.pickProjectFolder();
    if (!picked) return;
    try {
      const added = await tauriBridge.addProject(picked, undefined, undefined, seed);
      const list = await tauriBridge.listProjects();
      const target = list.find((p) => p.id === added.id) ?? added;
      setState((prev) => mergeProjectList(prev, list));
      await selectProject(target);
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleRemoveProject = async (id: string) => {
    try {
      await tauriBridge.removeProject(id);
      const list = await tauriBridge.listProjects();
      if (state.activeProjectId === id) {
        epochRef.current += 1;
        activeProjectRootRef.current = null;
        activeSessionIdRef.current = null;
        rpcRef.current?.disconnect();
        rpcRef.current = null;
      }
      setState((prev) => mergeProjectList(prev, list));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleOpenFileInDrawer = async (relativePath: string) => {
    if (!state.activeProject) return;
    const epoch = epochRef.current;
    try {
      const file = await tauriBridge.readProjectFile(
        state.activeProject.root_path,
        relativePath,
      );
      if (epochRef.current !== epoch) return;
      setState((prev) => ({
        ...openRightDrawer(prev, "code"),
        openFile: {
          path: file.path,
          language: file.language,
          content: file.content,
          savedContent: file.content,
        },
      }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleSaveOpenFile = async () => {
    if (!state.activeProject || !state.openFile) return;
    try {
      await tauriBridge.writeProjectFile(
        state.activeProject.root_path,
        state.openFile.path,
        state.openFile.content,
      );
      setState((prev) =>
        prev.openFile
          ? {
              ...prev,
              openFile: { ...prev.openFile, savedContent: prev.openFile.content },
            }
          : prev,
      );
      setPreviewRevision((v) => v + 1);
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleRefreshTerminalTasks = useCallback(async () => {
    const client = rpcRef.current;
    if (!client) return;
    const epoch = epochRef.current;
    try {
      const tasks = await refreshTerminalTasks(client, activeSessionIdRef.current);
      if (epochRef.current !== epoch) return;
      setState((prev) => applyTerminalTasks(prev, tasks));
    } catch {
      // Non-fatal
    }
  }, []);

  const handleSelectTerminalTask = useCallback(async (taskId: string) => {
    setState((prev) => ({
      ...openRightDrawer(prev, "terminal"),
      selectedTerminalTaskId: taskId,
    }));
    const client = rpcRef.current;
    if (!client) return;
    const epoch = epochRef.current;
    try {
      const res = await selectTerminalTask(client, taskId);
      if (epochRef.current !== epoch) return;
      setState((prev) => applyTerminalOutput(prev, taskId, res.lines ?? [], res.task));
    } catch {
      // Non-fatal if task was just created and has no buffered output yet
    }
  }, []);

  const handleOpenTerminalTask = useCallback(
    (taskId?: string) => {
      if (taskId) {
        void handleSelectTerminalTask(taskId);
      } else {
        setState((prev) => openRightDrawer(prev, "terminal"));
        void handleRefreshTerminalTasks().then(() => {
          setState((prev) => {
            if (prev.selectedTerminalTaskId) {
              void handleSelectTerminalTask(prev.selectedTerminalTaskId);
            }
            return prev;
          });
        });
      }
    },
    [handleRefreshTerminalTasks, handleSelectTerminalTask],
  );

  const handleStopTerminalTask = useCallback(async (taskId: string) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const res = await stopTerminalTask(client, taskId);
      setState((prev) => ({
        ...prev,
        terminalTasks: prev.terminalTasks.map((t) =>
          t.task_id === taskId ? res.task : t,
        ),
      }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleCompact = async () => {
    if (!rpcRef.current || !state.activeSessionId) return;
    try {
      await rpcRef.current.call("session.compact", { session_id: state.activeSessionId });
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleNewSession = async () => {
    if (!rpcRef.current || !state.activeProject) return;
    try {
      const res = await rpcRef.current.call<{ session_id: string }>("session.create", {
        profile: state.profile,
      });
      await hydrateFromDaemon(
        rpcRef.current,
        epochRef.current,
        state.activeProject.root_path,
        res.session_id,
      );
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleSelectSession = async (sessionId: string) => {
    if (!rpcRef.current || !state.activeProject) return;
    try {
      await hydrateFromDaemon(
        rpcRef.current,
        epochRef.current,
        state.activeProject.root_path,
        sessionId,
      );
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleSendPrompt = useCallback(
    async (prompt: string, modality: "text" | "voice" = "text") => {
      const client = rpcRef.current;
      const sessionId = activeSessionIdRef.current;
      if (!client || !sessionId) return;

      if (prompt === "/compact") {
        await handleCompact();
        return;
      }
      if (prompt === "/new") {
        await handleNewSession();
        return;
      }
      if (prompt === "/worktrees") {
        setState((prev) => openRightDrawer(prev, "swarm"));
        return;
      }
      if (prompt === "/automations") {
        setState((prev) => ({ ...prev, activeModalView: "automations" }));
        return;
      }
      if (prompt === "/skills" || prompt === "/mcp" || prompt.startsWith("/map")) {
        setState((prev) => ({ ...prev, activeModalView: "capabilities" }));
        return;
      }

      setState((prev) => ({
        ...prev,
        stream: [...prev.stream, { id: `user-${Date.now()}`, kind: "user", text: prompt }],
      }));

      try {
        await client.agentPrompt({
          session_id: sessionId,
          agent_id: "main",
          prompt,
          modality,
        });
      } catch (err) {
        setState((prev) => ({
          ...prev,
          errorBanner: err instanceof Error ? err.message : String(err),
        }));
      }
    },
    [],
  );



  const handleCancel = async () => {
    if (!rpcRef.current || !state.activeSessionId) return;
    try {
      await rpcRef.current.call("agent.cancel", { session_id: state.activeSessionId });
      setState((prev) => ({
        ...prev,
        agentState: "cancelled",
        pendingInputs: [],
        liveCodeStream: null,
      }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };



  const handleFetchLogs = useCallback(
    async (params: {
      limit?: number;
      level?: string;
      component?: string;
      search?: string;
    }): Promise<LogsTailResponse> => {
      if (!rpcRef.current) {
        return { log_dir: "", log_file: "", entries: [] };
      }
      return rpcRef.current.call<LogsTailResponse>("logs.tail", params);
    },
    [],
  );

  const handleExportLogs = useCallback(
    async (limit = 500): Promise<LogsExportResponse> => {
      if (!rpcRef.current) {
        return { log_dir: "", jsonl: "" };
      }
      return rpcRef.current.call<LogsExportResponse>("logs.export", { limit });
    },
    [],
  );

  const handleRespondAnswer = async (requestId: string, answer: string) => {
    if (!rpcRef.current) return;
    try {
      await rpcRef.current.call("input.respond", {
        request_id: requestId,
        answer,
      });
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };





  const handleReindexCapabilities = useCallback(async () => {
    const client = rpcRef.current;
    if (!client) return;
    await client.call("registry.reindex");
    const caps = await client.call<CapabilityDescriptor[]>("registry.list", {});
    setState((prev) => ({ ...prev, capabilities: caps ?? [] }));
  }, []);

  const handleRefreshMcp = useCallback(async () => {
    const client = rpcRef.current;
    if (!client) return;
    const res = await client.call<McpStatusResponse>("mcp.refresh", {}, 30_000);
    setState((prev) => ({
      ...prev,
      mcpServers: res.servers ?? [],
      brainMemory: res.brain_memory ?? prev.brainMemory,
    }));
  }, []);

  const handleCallMcpTool = useCallback(
    async (server: string, tool: string, args: Record<string, unknown>) => {
      const client = rpcRef.current;
      if (!client) throw new Error("Not connected to daemon");
      return client.call("mcp.call", { server, tool, arguments: args }, 30_000);
    },
    [],
  );



  const handleListCheckpoints = useCallback(
    async (sessionId: string): Promise<TurnCheckpointSummary[]> => {
      const client = rpcRef.current;
      if (!client) return [];
      const res = await client.checkpointList(sessionId);
      return res.checkpoints ?? [];
    },
    [],
  );

  const handleLoadCheckpointDiff = useCallback(
    async (sessionId: string, checkpointId: string): Promise<CheckpointDiffEntry[]> => {
      const client = rpcRef.current;
      if (!client) return [];
      const res = await client.checkpointDiff(sessionId, checkpointId);
      return res.diffs ?? [];
    },
    [],
  );

  const handleRestoreCheckpoint = useCallback(
    async (sessionId: string, checkpointId: string): Promise<CheckpointRestoreResult> => {
      const client = rpcRef.current;
      if (!client) {
        throw new Error("Not connected to daemon");
      }
      const res = await client.checkpointRestore(sessionId, checkpointId);
      const root = activeProjectRootRef.current;
      if (root) {
        void refreshFileTree(root, epochRef.current);
      }
      setPreviewRevision((v) => v + 1);
      return res;
    },
    [refreshFileTree],
  );

  const handleToggleBrowserDrawer = useCallback(() => {
    setState((prev) => {
      if (prev.rightDrawerOpen && prev.rightDrawerTab === "browser") {
        return closeRightDrawer(prev);
      }
      return openRightDrawer(prev, "browser");
    });
  }, []);

  const handleToggleHistoryDrawer = useCallback(() => {
    setState((prev) => {
      if (prev.rightDrawerOpen && prev.rightDrawerTab === "history") {
        return closeRightDrawer(prev);
      }
      return openRightDrawer(prev, "history");
    });
  }, []);





  return {
    handleRespondApproval,
    handleAddProject,
    handleRemoveProject,
    handleOpenFileInDrawer,
    handleSaveOpenFile,
    handleRefreshTerminalTasks,
    handleSelectTerminalTask,
    handleOpenTerminalTask,
    handleStopTerminalTask,
    handleCompact,
    handleNewSession,
    handleSelectSession,
    handleSendPrompt,
    handleCancel,
    handleFetchLogs,
    handleExportLogs,
    handleRespondAnswer,
    handleReindexCapabilities,
    handleRefreshMcp,
    handleCallMcpTool,
    handleListCheckpoints,
    handleLoadCheckpointDiff,
    handleRestoreCheckpoint,
    handleToggleBrowserDrawer,
    handleToggleHistoryDrawer,
  };
}
