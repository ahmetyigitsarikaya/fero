//! Swarm RPC action helpers.

import type {
  AgentProfile,
  ModelPoolResponse,
  SubagentReport,
  ThinkLevel,
  SubagentInspectResult,
  SubagentMergeResult,
  SubagentRunRow,
  SwarmConfig,
} from "../../lib/protocol";
import type { FeroRpcClient } from "../../lib/rpcClient";
import { createDefaultSwarmConfig } from "../defaults";
import type { SwarmStateSnapshot } from "../types";

export async function refreshSwarmState(
  client: FeroRpcClient,
  limit = 50,
): Promise<SwarmStateSnapshot> {
  const [cfgRes, poolRes, agentsRes, runsRes] = await Promise.all([
    client
      .call<SwarmConfig>("swarm.config.get")
      .catch(() => createDefaultSwarmConfig()),
    client
      .call<ModelPoolResponse>("swarm.model_pool")
      .catch(() => ({
        multi_provider_routing: false,
        allowed_providers: [],
        max_cost_tier: "high" as const,
        pool: [],
      })),
    client
      .call<{ agents: AgentProfile[] }>("swarm.agents.list")
      .catch(() => ({ agents: [] })),
    client
      .call<{ runs: SubagentRunRow[] }>("swarm.runs.list", { limit })
      .catch(() => ({ runs: [] })),
  ]);
  return {
    swarmConfig: cfgRes,
    modelPool: poolRes.pool ?? [],
    agentProfiles: agentsRes.agents ?? [],
    subagentRuns: runsRes.runs ?? [],
  };
}

export async function updateSwarmConfig(
  client: FeroRpcClient,
  patch: Partial<SwarmConfig>,
): Promise<SwarmConfig> {
  return client.call<SwarmConfig>(
    "swarm.config.set",
    patch as unknown as Record<string, unknown>,
  );
}

export async function upsertAgentProfile(
  client: FeroRpcClient,
  profile: AgentProfile,
): Promise<AgentProfile[]> {
  const payload = {
    ...profile,
    system_instructions: profile.system_instructions || profile.instructions || "",
  };
  const res = await client.call<{ agents: AgentProfile[] }>(
    "swarm.agents.upsert",
    payload as unknown as Record<string, unknown>,
  );
  return res.agents ?? [];
}

export async function deleteAgentProfile(
  client: FeroRpcClient,
  name: string,
): Promise<{ deleted: boolean; agents: AgentProfile[] }> {
  return client.call<{ deleted: boolean; agents: AgentProfile[] }>(
    "swarm.agents.delete",
    { name },
  );
}

export async function inspectSubagent(
  client: FeroRpcClient,
  agentId: string,
): Promise<SubagentInspectResult> {
  return client.call<SubagentInspectResult>("swarm.runs.inspect", {
    agent_id: agentId,
  });
}

export async function steerSubagent(
  client: FeroRpcClient,
  agentId: string,
  message: string,
): Promise<{ delivered: boolean }> {
  return client.call<{ delivered: boolean }>("swarm.runs.steer", {
    agent_id: agentId,
    message,
  });
}

export async function reassignSubagent(
  client: FeroRpcClient,
  params: {
    agent_id: string;
    provider: string;
    model: string;
    think_level?: ThinkLevel;
    instruction?: string;
  },
): Promise<SubagentReport> {
  return client.call<SubagentReport>(
    "swarm.runs.reassign",
    params as unknown as Record<string, unknown>,
    120_000,
  );
}

export async function resumeSubagent(
  client: FeroRpcClient,
  agentId: string,
  prompt?: string,
): Promise<SubagentReport> {
  return client.call<SubagentReport>(
    "swarm.runs.resume",
    {
      agent_id: agentId,
      ...(prompt ? { prompt } : {}),
    },
    120_000,
  );
}

export async function cancelSubagent(
  client: FeroRpcClient,
  agentId: string,
): Promise<{ cancelled: boolean }> {
  return client.call<{ cancelled: boolean }>("swarm.runs.cancel", {
    agent_id: agentId,
  });
}

export async function mergeSubagent(
  client: FeroRpcClient,
  agentId: string,
  strategy: "merge" | "squash" = "merge",
): Promise<SubagentMergeResult> {
  return client.call<SubagentMergeResult>("swarm.runs.merge", {
    agent_id: agentId,
    strategy,
  });
}


