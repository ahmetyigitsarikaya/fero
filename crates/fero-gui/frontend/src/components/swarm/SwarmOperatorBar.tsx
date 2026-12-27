//! Live operator control bar for steering, reassigning, resuming, merging, and cancelling a subagent.

import type { Dispatch, SetStateAction } from "react";
import {
  AlertTriangle,
  GitMerge,
  Loader2,
  Play,
  RotateCw,
  Send,
  Square,
} from "lucide-react";
import type { ModelPoolEntry, SwarmConfig } from "../../lib/protocol";
import type { UnifiedSubagentRun } from "./swarmTypes";

export interface SwarmOperatorBarProps {
  swarmConfig: SwarmConfig;
  activeRun: UnifiedSubagentRun;
  healthyPoolChoices: ModelPoolEntry[];
  steerInput: string;
  setSteerInput: Dispatch<SetStateAction<string>>;
  reassignTarget: string;
  setReassignTarget: Dispatch<SetStateAction<string>>;
  operatorBusy: string | null;
  operatorFeedback: {
    kind: "ok" | "err" | "warn";
    text: string;
    conflicts?: string[];
  } | null;
  onSteer: () => Promise<void>;
  onReassign: () => Promise<void>;
  onResume: () => Promise<void>;
  onMerge: (strategy: "merge" | "squash") => Promise<void>;
  onCancel: () => Promise<void>;
}

export function SwarmOperatorBar({
  swarmConfig,
  activeRun,
  healthyPoolChoices,
  steerInput,
  setSteerInput,
  reassignTarget,
  setReassignTarget,
  operatorBusy,
  operatorFeedback,
  onSteer,
  onReassign,
  onResume,
  onMerge,
  onCancel,
}: SwarmOperatorBarProps) {
  return (
    <>
      {operatorFeedback && (
        <div
          role="status"
          className={`notice-line ${
            operatorFeedback.kind === "err"
              ? "error"
              : operatorFeedback.kind === "warn"
                ? "warn"
                : ""
          }`}
        >
          <div>{operatorFeedback.text}</div>
          {operatorFeedback.conflicts && operatorFeedback.conflicts.length > 0 && (
            <div className="mono" style={{ fontSize: 11, marginTop: 4 }}>
              <AlertTriangle size={11} style={{ marginRight: 4, verticalAlign: "middle" }} />
              Conflict files: {operatorFeedback.conflicts.join(", ")}
            </div>
          )}
        </div>
      )}

      <div className="swarm-operator-bar">
        <div style={{ display: "flex", gap: 6, flex: 1, minWidth: 220 }}>
          <input
            type="text"
            className="input-field"
            style={{ flex: 1 }}
            aria-label="Steer subagent instruction"
            value={steerInput}
            onChange={(e) => setSteerInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void onSteer();
              }
            }}
            placeholder="Send live steering guidance to this subagent..."
          />
          <button
            type="button"
            className="btn btn-primary"
            disabled={operatorBusy !== null || !steerInput.trim()}
            onClick={() => void onSteer()}
          >
            <Send size={12} />
            Steer
          </button>
        </div>

        <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
          <select
            className="input-field mono"
            style={{ width: 190 }}
            aria-label="Reassign model"
            disabled={!swarmConfig.multi_provider_routing || operatorBusy !== null}
            title={
              swarmConfig.multi_provider_routing
                ? "Pick a healthy provider/model to reassign this subagent"
                : "Enable Multi-Provider Subagent Routing to reassign models"
            }
            value={reassignTarget}
            onChange={(e) => setReassignTarget(e.target.value)}
          >
            <option value="">Reassign model...</option>
            {healthyPoolChoices.map((e) => (
              <option key={`${e.provider}/${e.model}`} value={`${e.provider}/${e.model}`}>
                {e.provider}/{e.model} ({e.cost_tier})
              </option>
            ))}
          </select>
          <button
            type="button"
            className="btn"
            disabled={
              !swarmConfig.multi_provider_routing || !reassignTarget || operatorBusy !== null
            }
            onClick={() => void onReassign()}
          >
            {operatorBusy === "reassign" ? (
              <Loader2 size={12} className="spin" />
            ) : (
              <RotateCw size={12} />
            )}
            Reassign
          </button>

          <button
            type="button"
            className="btn"
            disabled={operatorBusy !== null}
            onClick={() => void onResume()}
          >
            <Play size={12} />
            Resume
          </button>

          <button
            type="button"
            className="btn btn-emerald"
            disabled={operatorBusy !== null || !activeRun.worktree_id}
            onClick={() => void onMerge("merge")}
          >
            <GitMerge size={12} />
            Merge Diff
          </button>

          <button
            type="button"
            className="btn btn-danger"
            disabled={operatorBusy !== null}
            onClick={() => void onCancel()}
          >
            <Square size={11} />
            Cancel
          </button>
        </div>
      </div>
    </>
  );
}
