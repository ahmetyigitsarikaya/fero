//! Compact form for spawning an isolated subagent with optional specialist profile.

import type { Dispatch, SetStateAction } from "react";
import { Play } from "lucide-react";
import type { AgentProfile } from "../../lib/protocol";

export interface SpawnSubagentFormProps {
  agentProfiles: AgentProfile[];
  spawnName: string;
  setSpawnName: Dispatch<SetStateAction<string>>;
  spawnRole: string;
  setSpawnRole: Dispatch<SetStateAction<string>>;
  spawnPrompt: string;
  setSpawnPrompt: Dispatch<SetStateAction<string>>;
  spawning: boolean;
  setSpawning: Dispatch<SetStateAction<boolean>>;
  onSpawnSubagent: (
    name: string,
    prompt: string,
    isolateWorktree: boolean,
    role?: string,
  ) => Promise<void>;
}

export function SpawnSubagentForm({
  agentProfiles,
  spawnName,
  setSpawnName,
  spawnRole,
  setSpawnRole,
  spawnPrompt,
  setSpawnPrompt,
  spawning,
  setSpawning,
  onSpawnSubagent,
}: SpawnSubagentFormProps) {
  return (
    <form
      className="card-surface"
      style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}
      onSubmit={async (e) => {
        e.preventDefault();
        if (!spawnPrompt.trim()) return;
        setSpawning(true);
        try {
          await onSpawnSubagent(
            spawnName.trim() || `worker-${Date.now().toString().slice(-4)}`,
            spawnPrompt.trim(),
            true,
            spawnRole || undefined,
          );
          setSpawnName("");
          setSpawnPrompt("");
        } finally {
          setSpawning(false);
        }
      }}
    >
      <select
        className="input-field mono"
        style={{ width: 140 }}
        aria-label="Specialist profile"
        value={spawnRole}
        onChange={(e) => setSpawnRole(e.target.value)}
      >
        <option value="">Default role</option>
        {agentProfiles.map((p) => (
          <option key={p.name} value={p.name}>
            {p.name}
          </option>
        ))}
      </select>
      <input
        className="input-field"
        style={{ width: 145 }}
        placeholder="Subagent name"
        aria-label="Subagent name"
        value={spawnName}
        onChange={(e) => setSpawnName(e.target.value)}
      />
      <input
        className="input-field"
        style={{ flex: 1, minWidth: 200 }}
        placeholder="Task prompt for isolated subagent..."
        aria-label="Subagent task prompt"
        value={spawnPrompt}
        onChange={(e) => setSpawnPrompt(e.target.value)}
      />
      <button
        type="submit"
        className="btn btn-primary"
        disabled={spawning || !spawnPrompt.trim()}
      >
        <Play size={13} strokeWidth={1.6} />
        {spawning ? "Spawning..." : "Spawn Subagent"}
      </button>
    </form>
  );
}
