//! HITL modal, blackboard, plan, checklist, verification gate, and timer event reducers.

import type { DaemonEvent } from "../../lib/protocol";
import type { FeroWorkbenchState } from "../types";

export function applyChatPlanDaemonEvent(
  state: FeroWorkbenchState,
  event: DaemonEvent,
): FeroWorkbenchState | null {
  switch (event.type) {
    case "input_requested": {
      const exists = state.pendingInputs.some(
        (r) => r.request_id === event.request.request_id,
      );
      return {
        ...state,
        activeSessionId: state.activeSessionId ?? event.request.session_id,
        agentState: "waiting_for_user",
        pendingInputs: exists
          ? state.pendingInputs
          : [...state.pendingInputs, event.request],
      };
    }


    case "input_resolved":
      return {
        ...state,
        pendingInputs: state.pendingInputs.filter(
          (r) => r.request_id !== event.request_id,
        ),
      };


    case "blackboard_updated":
      return {
        ...state,
        blackboardFeed: [
          {
            key: event.key,
            agent_id: event.agent_id,
            session_id: event.session_id,
            updated_at: new Date().toISOString(),
          },
          ...state.blackboardFeed.slice(0, 49),
        ],
      };


    case "task_checklist_updated":
      return {
        ...state,
        taskChecklist: event.items ?? [],
      };


    case "plan_updated":
      return {
        ...state,
        activePlan: event.plan,
      };


    case "verification_gate_evaluated":
      return {
        ...state,
        verificationGate: event.result,
      };


    case "loop_breaker_triggered":
      return {
        ...state,
        loopBreakerNotice: {
          turn: event.turn,
          stream_kind: event.stream_kind,
          reason: event.reason,
          attempt: event.attempt,
          switched_to_provider: event.switched_to_provider ?? null,
          switched_to_model: event.switched_to_model ?? null,
        },
      };


    case "completion_nudge":
      return {
        ...state,
        completionNudge: {
          nudge_count: event.nudge_count,
          max_nudges: event.max_nudges,
          reason: event.reason,
        },
      };


    case "loop_exited":
      return {
        ...state,
        loopExitReason: event.reason,
      };


    case "task_timer_updated":
      return {
        ...state,
        taskTimer: {
          started_at_ms: event.started_at_ms,
          ended_at_ms: event.ended_at_ms ?? null,
          duration_ms: event.duration_ms ?? null,
          budget_secs: event.budget_secs ?? null,
        },
      };


    default:
      return null;
  }
}
