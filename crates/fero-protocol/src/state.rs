//! Agent lifecycle state, Human-in-the-Loop request/response payloads.

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::permission::ActionKind;

/// Explicit lifecycle states of an agent task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Idle,
    Planning,
    Running,
    WaitingForUser,
    Resumed,
    Completed,
    Failed,
    Cancelled,
}

impl AgentState {
    /// Whether the state machine permits `self -> next`.
    ///
    /// Legal flow: `Idle -> Planning -> Running -> WaitingForUser -> Resumed -> Running`
    /// terminating in `Completed | Failed | Cancelled`.
    pub fn can_transition_to(self, next: Self) -> bool {
        use AgentState::{
            Cancelled, Completed, Failed, Idle, Planning, Resumed, Running, WaitingForUser,
        };
        matches!(
            (self, next),
            (Idle, Planning)
                | (Idle, Cancelled)
                | (Planning, Running)
                | (Planning, WaitingForUser)
                | (Planning, Failed)
                | (Planning, Cancelled)
                | (Running, WaitingForUser)
                | (Running, Completed)
                | (Running, Failed)
                | (Running, Cancelled)
                | (WaitingForUser, Resumed)
                | (WaitingForUser, Failed)
                | (WaitingForUser, Cancelled)
                | (Resumed, Running)
                | (Resumed, Planning)
                | (Resumed, WaitingForUser)
                | (Resumed, Failed)
                | (Resumed, Cancelled)
        )
    }

    /// Terminal states never transition again.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

impl fmt::Display for AgentState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Idle => "Idle",
            Self::Planning => "Planning",
            Self::Running => "Running",
            Self::WaitingForUser => "WaitingForUser",
            Self::Resumed => "Resumed",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        };
        f.write_str(label)
    }
}

/// Why an agent suspended into `WaitingForUser`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InputKind {
    /// A clarifying question for the user.
    ClarificationQuestion {
        prompt: String,
        #[serde(default)]
        options: Vec<String>,
        #[serde(default)]
        allow_freeform: bool,
    },
    /// A permission approval request for a gated action.
    PermissionApproval {
        action: ActionKind,
        target: String,
        rationale: String,
    },
}

/// Broadcast to every connected client when the agent needs human input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputRequest {
    pub request_id: Uuid,
    pub session_id: Uuid,
    pub agent_id: String,
    pub kind: InputKind,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_model: Option<String>,
}

impl InputRequest {
    pub fn new(session_id: Uuid, agent_id: impl Into<String>, kind: InputKind) -> Self {
        Self {
            request_id: Uuid::new_v4(),
            session_id,
            agent_id: agent_id.into(),
            kind,
            created_at: Utc::now(),
            origin_agent_id: None,
            origin_role: None,
            origin_provider: None,
            origin_model: None,
        }
    }

    pub fn with_origin(
        mut self,
        agent_id: impl Into<String>,
        role: impl Into<String>,
        provider: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        self.origin_agent_id = Some(agent_id.into());
        self.origin_role = Some(role.into());
        self.origin_provider = Some(provider.into());
        self.origin_model = Some(model.into());
        self
    }
}

/// Structured user decision for a permission approval request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum InputDecision {
    AllowOnce,
    AllowSession,
    AllowAlways,
    Deny {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    ApproveWithModifiedArgs {
        args: serde_json::Value,
    },
}

/// Sent by any connected client (`input.respond`) to resume a suspended agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputResponse {
    pub request_id: Uuid,
    #[serde(default)]
    pub approved: Option<bool>,
    #[serde(default)]
    pub answer: Option<String>,
    #[serde(default)]
    pub selected_option: Option<String>,
    #[serde(default)]
    pub remember_for_session: bool,
    #[serde(default)]
    pub remember_always: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_args: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<InputDecision>,
}

impl InputResponse {
    /// Free-form or option-based answer to a clarifying question.
    pub fn answer(request_id: Uuid, answer: impl Into<String>) -> Self {
        Self {
            request_id,
            approved: None,
            answer: Some(answer.into()),
            selected_option: None,
            remember_for_session: false,
            remember_always: false,
            reason: None,
            modified_args: None,
            decision: None,
        }
    }

    /// Approve/deny a permission request, optionally remembering for the session.
    pub fn approval(request_id: Uuid, approved: bool, remember_for_session: bool) -> Self {
        Self {
            request_id,
            approved: Some(approved),
            answer: None,
            selected_option: None,
            remember_for_session,
            remember_always: false,
            reason: None,
            modified_args: None,
            decision: Some(if approved {
                if remember_for_session {
                    InputDecision::AllowSession
                } else {
                    InputDecision::AllowOnce
                }
            } else {
                InputDecision::Deny { reason: None }
            }),
        }
    }

    /// Construct a response from a rich `InputDecision`.
    pub fn with_decision(request_id: Uuid, decision: InputDecision) -> Self {
        let (approved, remember_for_session, remember_always, reason, modified_args) =
            match &decision {
                InputDecision::AllowOnce => (Some(true), false, false, None, None),
                InputDecision::AllowSession => (Some(true), true, false, None, None),
                InputDecision::AllowAlways => (Some(true), true, true, None, None),
                InputDecision::Deny { reason } => (Some(false), false, false, reason.clone(), None),
                InputDecision::ApproveWithModifiedArgs { args } => {
                    (Some(true), false, false, None, Some(args.clone()))
                }
            };
        Self {
            request_id,
            approved,
            answer: None,
            selected_option: None,
            remember_for_session,
            remember_always,
            reason,
            modified_args,
            decision: Some(decision),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_path_and_waiting_for_user_path_are_legal() {
        let chain = [
            AgentState::Idle,
            AgentState::Planning,
            AgentState::Running,
            AgentState::WaitingForUser,
            AgentState::Resumed,
            AgentState::Running,
            AgentState::Completed,
        ];
        for pair in chain.windows(2) {
            assert!(
                pair[0].can_transition_to(pair[1]),
                "{:?} -> {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn terminal_states_and_illegal_skips_are_rejected() {
        assert!(!AgentState::Idle.can_transition_to(AgentState::Running));
        assert!(!AgentState::Completed.can_transition_to(AgentState::Running));
        assert!(!AgentState::Failed.can_transition_to(AgentState::Planning));
        assert!(!AgentState::Cancelled.can_transition_to(AgentState::Idle));
        assert!(!AgentState::Idle.can_transition_to(AgentState::Completed));
        assert!(AgentState::Completed.is_terminal());
    }

    #[test]
    fn input_kind_uses_internal_tag() {
        let kind = InputKind::PermissionApproval {
            action: ActionKind::RunShell,
            target: "cargo test".into(),
            rationale: "run tests".into(),
        };
        let value = serde_json::to_value(&kind).expect("serialize");
        assert_eq!(value["kind"], "permission_approval");
    }
}
