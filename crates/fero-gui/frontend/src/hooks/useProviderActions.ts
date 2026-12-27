//! Provider, model discovery/selection, permission rules, full config, doctor, and UI prefs callbacks.

import { useCallback, type Dispatch, type MutableRefObject, type SetStateAction } from "react";
import type {
  ConfigUpdatePatch,
  DiscoveredModel,
  DoctorReport,
  ModelSelectResponse,
  PermissionProfile,
  ProviderDeleteResponse,
  ProviderModelTogglePayload,
  ProviderModelToggleResponse,
  ProviderModelsResponse,
  ProviderTestResult,
  ProviderUpsertPayload,
  ProviderUpsertResponse,
  ThinkLevel,
  ThinkingSetResponse,
  UiPreferences,
} from "../lib/protocol";
import type { FeroRpcClient } from "../lib/rpcClient";
import {
  addPermissionRule,
  applyFullConfig,
  applyModelPool,
  applyModelSelectResponse,
  applyPermissionRules,
  applyProviderModelsToggle,
  deletePermissionRule,
  refreshFullConfig,
  resetModelBreaker,
  runDoctorCheck,
  setUiPrefs,
  toggleProviderModel,
  updateFullConfig,
  type FeroWorkbenchState,
} from "../store/useFeroStore";

export interface UseProviderActionsParams {
  rpcRef: MutableRefObject<FeroRpcClient | null>;
  epochRef: MutableRefObject<number>;
  state: FeroWorkbenchState;
  setState: Dispatch<SetStateAction<FeroWorkbenchState>>;
  handleRefreshSwarm: () => Promise<void>;
}

export function useProviderActions({
  rpcRef,
  epochRef,
  state,
  setState,
  handleRefreshSwarm,
}: UseProviderActionsParams) {
  const handleChangeProfile = async (profile: PermissionProfile) => {
    if (!rpcRef.current) return;
    try {
      await rpcRef.current.call("profile.set", { profile });
      setState((prev) => ({ ...prev, profile }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  const handleCycleProfile = () => {
    const order: PermissionProfile[] = ["safe", "dev", "turbo"];
    const next = order[(order.indexOf(state.profile) + 1) % order.length];
    void handleChangeProfile(next);
  };

  const handleSelectModel = async (provider: string, model?: string) => {
    if (!rpcRef.current) return;
    try {
      const res = await rpcRef.current.call<ModelSelectResponse>("model.select", {
        provider,
        ...(model ? { model } : {}),
      });
      setState((prev) => applyModelSelectResponse(prev, res));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
      throw err;
    }
  };

  const handleDiscoverModels = async (provider: string): Promise<DiscoveredModel[]> => {
    if (!rpcRef.current) return [];
    const res = await rpcRef.current.call<ProviderModelsResponse>(
      "provider.models",
      { provider },
      20_000,
    );
    return res.models ?? [];
  };

  const handleToggleProviderModel = async (
    payload: ProviderModelTogglePayload,
  ): Promise<ProviderModelToggleResponse> => {
    if (!rpcRef.current) {
      throw new Error("Not connected to daemon");
    }
    const res = await toggleProviderModel(rpcRef.current, payload);
    setState((prev) => applyProviderModelsToggle(prev, res));
    return res;
  };

  const handleUpsertProvider = async (payload: ProviderUpsertPayload) => {
    if (!rpcRef.current) return;
    const res = await rpcRef.current.call<ProviderUpsertResponse>(
      "provider.upsert",
      payload as unknown as Record<string, unknown>,
    );
    setState((prev) => {
      const nextOpts = res.providers ?? prev.modelOptions;
      const activeOpt = nextOpts.find((m) => m.is_active || m.active);
      const nextMax =
        (activeOpt?.context_window && activeOpt.context_window > 0
          ? activeOpt.context_window
          : null) ?? prev.maxTokens;
      return {
        ...prev,
        modelOptions: nextOpts,
        maxTokens: nextMax,
        health: prev.health ? { ...prev.health, max_context_tokens: nextMax } : null,
      };
    });
  };

  const handleDeleteProvider = async (name: string) => {
    if (!rpcRef.current) return;
    const res = await rpcRef.current.call<ProviderDeleteResponse>("provider.delete", {
      name,
    });
    setState((prev) => {
      const nextOpts = res.providers ?? prev.modelOptions;
      const activeOpt = nextOpts.find((m) => m.is_active || m.active);
      const nextMax =
        (activeOpt?.context_window && activeOpt.context_window > 0
          ? activeOpt.context_window
          : null) ?? prev.maxTokens;
      return {
        ...prev,
        modelOptions: nextOpts,
        maxTokens: nextMax,
        health: prev.health ? { ...prev.health, max_context_tokens: nextMax } : null,
      };
    });
  };

  const handleTestProvider = async (name: string): Promise<ProviderTestResult> => {
    if (!rpcRef.current) {
      return { ok: false, latency_ms: 0, discovered_models: [], error: "Not connected" };
    }
    return rpcRef.current.call<ProviderTestResult>("provider.test", { name }, 20_000);
  };

  const handleChangeThinkLevel = async (level: ThinkLevel) => {
    if (!rpcRef.current) return;
    try {
      const res = await rpcRef.current.call<ThinkingSetResponse>("thinking.set", {
        level,
      });
      setState((prev) => ({
        ...prev,
        thinkLevel: res.think_level,
        health: prev.health ? { ...prev.health, think_level: res.think_level } : null,
      }));
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  };



  const handleRefreshFullConfig = useCallback(async () => {
    const client = rpcRef.current;
    if (!client) return;
    const epoch = epochRef.current;
    try {
      const res = await refreshFullConfig(client);
      if (epochRef.current !== epoch) return;
      setState((prev) =>
        applyPermissionRules(applyFullConfig(prev, res.config), res.rules),
      );
    } catch (err) {
      setState((prev) => ({
        ...prev,
        errorBanner: err instanceof Error ? err.message : String(err),
      }));
    }
  }, []);

  const handleUpdateFullConfig = useCallback(
    async (patch: ConfigUpdatePatch) => {
      const client = rpcRef.current;
      if (!client) return;
      const res = await updateFullConfig(client, patch);
      await handleRefreshFullConfig();
      await handleRefreshSwarm();
      return res;
    },
    [handleRefreshFullConfig, handleRefreshSwarm],
  );

  const handleAddPermissionRule = useCallback(
    async (action: string, target: string) => {
      const client = rpcRef.current;
      if (!client) return;
      const rules = await addPermissionRule(client, action, target);
      setState((prev) => applyPermissionRules(prev, rules));
    },
    [],
  );

  const handleDeletePermissionRule = useCallback(
    async (action: string, target: string) => {
      const client = rpcRef.current;
      if (!client) return;
      const res = await deletePermissionRule(client, action, target);
      setState((prev) => applyPermissionRules(prev, res.rules ?? []));
    },
    [],
  );

  const handleResetModelBreaker = useCallback(
    async (provider: string, model?: string) => {
      const client = rpcRef.current;
      if (!client) return;
      try {
        const res = await resetModelBreaker(client, provider, model);
        setState((prev) => applyModelPool(prev, res.pool ?? prev.modelPool));
      } catch (err) {
        setState((prev) => ({
          ...prev,
          errorBanner: err instanceof Error ? err.message : String(err),
        }));
      }
    },
    [],
  );

  const handleRunDoctor = useCallback(async (): Promise<DoctorReport | null> => {
    const client = rpcRef.current;
    if (!client) return null;
    const report = await runDoctorCheck(client);
    setState((prev) => ({
      ...prev,
      doctorReport: report,
      brainMemory: report.brain_memory ?? prev.brainMemory,
    }));
    return report;
  }, []);

  const handleSetUiPrefs = useCallback((patch: Partial<UiPreferences>) => {
    setState((prev) => setUiPrefs(prev, patch));
  }, []);



  return {
    handleChangeProfile,
    handleCycleProfile,
    handleSelectModel,
    handleDiscoverModels,
    handleToggleProviderModel,
    handleUpsertProvider,
    handleDeleteProvider,
    handleTestProvider,
    handleChangeThinkLevel,
    handleRefreshFullConfig,
    handleUpdateFullConfig,
    handleAddPermissionRule,
    handleDeletePermissionRule,
    handleResetModelBreaker,
    handleRunDoctor,
    handleSetUiPrefs,
  };
}
