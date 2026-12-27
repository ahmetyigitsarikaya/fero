//! Provider/model selection, full config, permissions, and model pool reducers.

import type {
  DaemonEvent,
  FeroFullConfig,
  ModelListResponse,
  ModelPoolEntry,
  ModelSelectResponse,
  PermissionRule,
  ProviderListResponse,
  ProviderModelTogglePayload,
  ProviderModelToggleResponse,
} from "../../lib/protocol";
import type { FeroRpcClient, InteractionConfig } from "../../lib/rpcClient";
import { nextEntryId } from "../defaults";
import { resolveActiveModelCapabilities } from "./chatSlice";
import type { FeroWorkbenchState } from "../types";

export function applyFullConfig(
  state: FeroWorkbenchState,
  config: FeroFullConfig & { interaction?: InteractionConfig },
): FeroWorkbenchState {
  return {
    ...state,
    fullConfig: config,
    swarmConfig: config.swarm,
    profile: config.permissions.active_profile,
    thinkLevel: config.llm.think_level,
    maxTokens:
      config.llm.max_context_tokens > 0
        ? config.llm.max_context_tokens
        : state.maxTokens,
    permissionRules: config.permissions.allow_always_rules ?? [],
    ...(config.interaction
      ? {
          interaction: {
            ...state.interaction,
            enabled: config.interaction.enabled,
          },
        }
      : {}),
  };
}

export function applyPermissionRules(
  state: FeroWorkbenchState,
  rules: PermissionRule[],
): FeroWorkbenchState {
  return {
    ...state,
    permissionRules: rules,
    fullConfig: state.fullConfig
      ? {
          ...state.fullConfig,
          permissions: {
            ...state.fullConfig.permissions,
            allow_always_rules: rules,
          },
        }
      : null,
  };
}

export function applyModelPool(
  state: FeroWorkbenchState,
  pool: ModelPoolEntry[],
): FeroWorkbenchState {
  return {
    ...state,
    modelPool: pool,
  };
}


export function applyModelListResponse(
  state: FeroWorkbenchState,
  res: ProviderListResponse | ModelListResponse,
): FeroWorkbenchState {
  const providers = res.providers ?? state.modelOptions;
  const caps = resolveActiveModelCapabilities(
    providers,
    res.active_provider,
    res.active_model,
    state.health,
  );
  return {
    ...state,
    modelOptions: providers,
    providerPresets:
      "presets" in res && res.presets ? res.presets : state.providerPresets,
    thinkLevel: res.think_level ?? state.thinkLevel,
    maxTokens: caps.contextWindow,
    health: state.health
      ? {
          ...state.health,
          provider: res.active_provider || state.health.provider,
          active_provider: res.active_provider || state.health.active_provider,
          model: res.active_model || state.health.model,
          active_model: res.active_model || state.health.active_model,
          max_context_tokens: caps.contextWindow,
          think_level: res.think_level ?? state.health.think_level,
          supports_thinking: caps.supportsThinking,
          supported_think_levels: caps.supportedThinkLevels,
        }
      : null,
  };
}

export function applyModelSelectResponse(
  state: FeroWorkbenchState,
  res: ModelSelectResponse,
): FeroWorkbenchState {
  const nextOpts = res.providers ?? state.modelOptions;
  const caps = resolveActiveModelCapabilities(
    nextOpts,
    res.active_provider,
    res.active_model,
    state.health,
  );
  return {
    ...state,
    modelOptions: nextOpts,
    maxTokens: caps.contextWindow,
    thinkLevel: res.think_level ?? state.thinkLevel,
    health: state.health
      ? {
          ...state.health,
          provider: res.active_provider,
          active_provider: res.active_provider,
          model: res.active_model,
          active_model: res.active_model,
          max_context_tokens: caps.contextWindow,
          think_level: res.think_level ?? state.health.think_level,
          supports_thinking: caps.supportsThinking,
          supported_think_levels: caps.supportedThinkLevels,
        }
      : null,
  };
}

export function applyProviderModelsToggle(
  state: FeroWorkbenchState,
  res: ProviderModelToggleResponse,
): FeroWorkbenchState {
  const nextOpts =
    res.providers && res.providers.length > 0
      ? res.providers
      : state.modelOptions.map((opt) =>
          opt.id === res.provider || opt.provider === res.provider
            ? { ...opt, models: res.models }
            : opt,
        );
  const activeProvider =
    state.health?.active_provider || state.health?.provider || undefined;
  const activeModel =
    state.health?.active_model || state.health?.model || undefined;
  const caps = resolveActiveModelCapabilities(
    nextOpts,
    activeProvider,
    activeModel,
    state.health,
  );
  return {
    ...state,
    modelOptions: nextOpts,
    maxTokens: caps.contextWindow,
    health: state.health
      ? {
          ...state.health,
          max_context_tokens: caps.contextWindow,
          supports_thinking: caps.supportsThinking,
          supported_think_levels: caps.supportedThinkLevels,
        }
      : null,
  };
}

export async function toggleProviderModel(
  client: FeroRpcClient,
  payload: ProviderModelTogglePayload,
): Promise<ProviderModelToggleResponse> {
  return client.call<ProviderModelToggleResponse>(
    "provider.models.toggle",
    payload as unknown as Record<string, unknown>,
  );
}


export function applySettingsDaemonEvent(
  state: FeroWorkbenchState,
  event: DaemonEvent,
): FeroWorkbenchState | null {
  switch (event.type) {
    case "profile_changed":
      return {
        ...state,
        profile: event.current,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("notice"),
            kind: "notice",
            level: "info",
            text: `Permission profile switched to ${event.current.toUpperCase()}.`,
          },
        ],
      };


    case "config_changed":
      return {
        ...state,
        configRevision: state.configRevision + 1,
      };


    default:
      return null;
  }
}
