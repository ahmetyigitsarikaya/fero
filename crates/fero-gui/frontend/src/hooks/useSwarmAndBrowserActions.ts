//! Swarm orchestration, worktree, and sandboxed Chromium browser RPC callbacks.

import { useCallback, type Dispatch, type MutableRefObject, type SetStateAction } from "react";
import type { AgentProfile, SwarmConfig, SwarmTaskStatus, WorktreeInfo } from "../lib/protocol";
import type {
  BrowserKeyInputParams,
  BrowserMouseInputParams,
  BrowserPickElementResult,
  BrowserViewportParams,
  FeroRpcClient,
} from "../lib/rpcClient";
import {
  applyBrowserStatus,
  cancelSubagent,
  clearBrowserConsoleEvents,
  clearBrowserNetworkEvents,
  deleteAgentProfile,
  inspectSubagent,
  mergeSubagent,
  openRightDrawer,
  reassignSubagent,
  refreshSwarmState,
  resumeSubagent,
  steerSubagent,
  updateSwarmConfig,
  upsertAgentProfile,
  type FeroWorkbenchState,
} from "../store/useFeroStore";

export interface UseSwarmAndBrowserActionsParams {
  rpcRef: MutableRefObject<FeroRpcClient | null>;
  epochRef: MutableRefObject<number>;
  refreshFileTree: (projectRoot: string, epoch: number) => Promise<void>;
  state: FeroWorkbenchState;
  setState: Dispatch<SetStateAction<FeroWorkbenchState>>;
}

export function useSwarmAndBrowserActions({
  rpcRef,
  epochRef,
  refreshFileTree,
  state,
  setState,
}: UseSwarmAndBrowserActionsParams) {
  const handleRefreshSwarm = useCallback(async () => {
    const client = rpcRef.current;
    if (!client) return;
    const epoch = epochRef.current;
    try {
      const [swarmV2, wtRes, swarmRes] = await Promise.all([
        refreshSwarmState(client),
        client
          .call<{ worktrees: WorktreeInfo[] }>("worktree.list")
          .catch(() => ({ worktrees: [] })),
        client
          .call<{ tasks: SwarmTaskStatus[] }>("swarm.status")
          .catch(() => ({ tasks: [] })),
      ]);
      if (epochRef.current !== epoch) return;
      setState((prev) => ({
        ...prev,
        swarmConfig: swarmV2.swarmConfig,
        modelPool: swarmV2.modelPool,
        agentProfiles: swarmV2.agentProfiles,
        subagentRuns: swarmV2.subagentRuns,
        worktrees: wtRes.worktrees ?? prev.worktrees,
        swarmTasks: swarmRes.tasks ?? prev.swarmTasks,
      }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleUpdateSwarmConfig = useCallback(async (patch: Partial<SwarmConfig>) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const updated = await updateSwarmConfig(client, patch);
      setState((prev) => ({ ...prev, swarmConfig: updated }));
      const poolRes = await refreshSwarmState(client);
      setState((prev) => ({ ...prev, modelPool: poolRes.modelPool }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleUpsertAgentProfile = useCallback(async (profile: AgentProfile) => {
    const client = rpcRef.current;
    if (!client) return;
    const agents = await upsertAgentProfile(client, profile);
    setState((prev) => ({ ...prev, agentProfiles: agents }));
  }, []);

  const handleDeleteAgentProfile = useCallback(async (name: string) => {
    const client = rpcRef.current;
    if (!client) return;
    const res = await deleteAgentProfile(client, name);
    setState((prev) => ({ ...prev, agentProfiles: res.agents }));
  }, []);

  const handleInspectSubagent = useCallback(async (agentId: string) => {
    setState((prev) => ({
      ...openRightDrawer(prev, "swarm"),
      selectedSubagentId: agentId,
    }));
    const client = rpcRef.current;
    if (!client) return;
    try {
      const info = await inspectSubagent(client, agentId);
      setState((prev) =>
        prev.selectedSubagentId === agentId ? { ...prev, subagentInspect: info } : prev,
      );
    } catch {
      // Live-only subagent may not be persisted yet
    }
  }, []);

  const handleSteerSubagent = useCallback(async (agentId: string, message: string) => {
    const client = rpcRef.current;
    if (!client) return;
    await steerSubagent(client, agentId, message);
  }, []);

  const handleReassignSubagent = useCallback(
    async (agentId: string, provider: string, model: string) => {
      const client = rpcRef.current;
      if (!client) return;
      await reassignSubagent(client, { agent_id: agentId, provider, model });
      await handleRefreshSwarm();
      await handleInspectSubagent(agentId);
    },
    [handleInspectSubagent, handleRefreshSwarm],
  );

  const handleResumeSubagent = useCallback(
    async (agentId: string, prompt?: string) => {
      const client = rpcRef.current;
      if (!client) return;
      await resumeSubagent(client, agentId, prompt);
      await handleRefreshSwarm();
      await handleInspectSubagent(agentId);
    },
    [handleInspectSubagent, handleRefreshSwarm],
  );

  const handleCancelSubagent = useCallback(
    async (agentId: string) => {
      const client = rpcRef.current;
      if (!client) return;
      await cancelSubagent(client, agentId);
      await handleRefreshSwarm();
    },
    [handleRefreshSwarm],
  );

  const handleMergeSubagent = useCallback(
    async (agentId: string, strategy: "merge" | "squash" = "merge") => {
      const client = rpcRef.current;
      if (!client) {
        return { merged: false, message: "Not connected" };
      }
      const res = await mergeSubagent(client, agentId, strategy);
      await handleRefreshSwarm();
      if (state.activeProject) {
        void refreshFileTree(state.activeProject.root_path, epochRef.current);
      }
      return res;
    },
    [handleRefreshSwarm, refreshFileTree, state.activeProject],
  );



  const handleBrowserOpen = useCallback(async (url?: string, headless = true) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const status = await client.browserOpen({
        ...(url ? { url } : {}),
        headless,
      });
      setState((prev) => applyBrowserStatus(prev, status));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleBrowserNavigate = useCallback(async (url: string) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const res = await client.browserNavigate(url);
      setState((prev) => ({
        ...prev,
        browser: {
          ...prev.browser,
          url: res.url || url,
          title: res.title || prev.browser.title,
        },
      }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleBrowserPause = useCallback(async (paused: boolean) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const status = await client.browserPause(paused);
      setState((prev) => applyBrowserStatus(prev, status));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleBrowserMouseInput = useCallback(async (params: BrowserMouseInputParams) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      await client.browserMouseInput(params);
    } catch {
      // Non-fatal transient input forwarding error
    }
  }, []);

  const handleBrowserKeyInput = useCallback(async (params: BrowserKeyInputParams) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      await client.browserKeyInput(params);
    } catch {
      // Non-fatal transient input forwarding error
    }
  }, []);

  const handleBrowserClose = useCallback(async () => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const status = await client.browserClose();
      setState((prev) => applyBrowserStatus(prev, status));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleClearBrowserConsole = useCallback(() => {
    setState((prev) => clearBrowserConsoleEvents(prev));
  }, []);

  const handleClearBrowserNetwork = useCallback(() => {
    setState((prev) => clearBrowserNetworkEvents(prev));
  }, []);

  const handleBrowserViewport = useCallback(async (params: BrowserViewportParams) => {
    const client = rpcRef.current;
    if (!client) return;
    try {
      const status = await client.browserViewport(params);
      setState((prev) => applyBrowserStatus(prev, status));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleBrowserPickElement = useCallback(
    async (x: number, y: number): Promise<BrowserPickElementResult | null> => {
      const client = rpcRef.current;
      if (!client) return null;
      try {
        return await client.browserPickElement(x, y);
      } catch (err) {
        setState((prev) => ({
          ...prev,
          errorBanner: err instanceof Error ? err.message : String(err),
        }));
        return null;
      }
    },
    [],
  );

  const handleInsertIntoChat = useCallback((snippet: string) => {
    const applyToComposer = () => {
      const el = document.querySelector<HTMLTextAreaElement>("textarea.chat-textarea");
      if (!el) return;
      const existing = el.value;
      const separator =
        existing.length === 0 ? "" : existing.endsWith("\n") || existing.endsWith(" ") ? "" : "\n";
      const nextValue = `${existing}${separator}${snippet}`;
      const descriptor = Object.getOwnPropertyDescriptor(
        window.HTMLTextAreaElement.prototype,
        "value",
      );
      if (descriptor?.set) {
        descriptor.set.call(el, nextValue);
      } else {
        el.value = nextValue;
      }
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.focus();
      el.setSelectionRange(nextValue.length, nextValue.length);
    };

    setState((prev) =>
      prev.rightDrawerMaximized ? { ...prev, rightDrawerMaximized: false } : prev,
    );
    window.setTimeout(applyToComposer, 0);
  }, []);



  return {
    handleRefreshSwarm,
    handleUpdateSwarmConfig,
    handleUpsertAgentProfile,
    handleDeleteAgentProfile,
    handleInspectSubagent,
    handleSteerSubagent,
    handleReassignSubagent,
    handleResumeSubagent,
    handleCancelSubagent,
    handleMergeSubagent,
    handleBrowserOpen,
    handleBrowserNavigate,
    handleBrowserPause,
    handleBrowserMouseInput,
    handleBrowserKeyInput,
    handleBrowserClose,
    handleClearBrowserConsole,
    handleClearBrowserNetwork,
    handleBrowserViewport,
    handleBrowserPickElement,
    handleInsertIntoChat,
  };
}
