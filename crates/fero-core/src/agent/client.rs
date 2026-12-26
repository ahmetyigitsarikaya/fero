//! Ergonomic library-style Core Agent API (`Daemon::agent()` / `FeroAgentClient`).
//!
//! Provides a unified single-line builder for launching main or sub-agent sessions
//! over shared `fero-core` infrastructure (`AgentRuntime`, `ProviderRouter`, `SwarmCoordinator`,
//! `InteractionManager`, `BrowserManager`, `McpManager`, and 7-layer `ContextEngine`).

use std::sync::Arc;

use fero_protocol::{
    AgentIdentity, ContextBudget, InputModality, PermissionProfile, SessionKind, ThinkingConfig,
};
use uuid::Uuid;

use crate::error::Result;
use crate::state_machine::AgentRuntime;
use crate::storage::SqliteStore;

/// Builder for configuring and spawning an isolated or workspace-bound Fero agent handle.
#[derive(Clone)]
pub struct AgentLaunchBuilder {
    storage: Arc<SqliteStore>,
    state_machine: AgentRuntime,
    workspace_root: String,
    default_profile: PermissionProfile,
    session_kind: SessionKind,
    identity: Option<AgentIdentity>,
    model_override: Option<String>,
    thinking: ThinkingConfig,
    context_budget: ContextBudget,
    inherit_full_capabilities: bool,
}

impl AgentLaunchBuilder {
    pub fn new(
        storage: Arc<SqliteStore>,
        state_machine: AgentRuntime,
        workspace_root: String,
        default_profile: PermissionProfile,
    ) -> Self {
        Self {
            storage,
            state_machine,
            workspace_root,
            default_profile,
            session_kind: SessionKind::MainWorkspace,
            identity: None,
            model_override: None,
            thinking: ThinkingConfig::default(),
            context_budget: ContextBudget::default(),
            inherit_full_capabilities: true,
        }
    }

    pub fn session_kind(mut self, kind: SessionKind) -> Self {
        self.session_kind = kind;
        self
    }

    pub fn identity(mut self, identity: AgentIdentity) -> Self {
        self.identity = Some(identity);
        self
    }

    pub fn model_override(mut self, model: Option<String>) -> Self {
        self.model_override = model;
        self
    }

    pub fn thinking(mut self, thinking: ThinkingConfig) -> Self {
        self.thinking = thinking;
        self
    }

    pub fn context_budget(mut self, budget: ContextBudget) -> Self {
        self.context_budget = budget;
        self
    }

    pub fn inherit_full_capabilities(mut self, inherit: bool) -> Self {
        self.inherit_full_capabilities = inherit;
        self
    }

    /// Spawn a configured `AgentHandle` backed by a persistent SQLite session of `session_kind`.
    pub async fn spawn(self) -> Result<AgentHandle> {
        let session_id = Uuid::new_v4();
        self.storage
            .create_session_with_kind(
                session_id,
                &self.workspace_root,
                self.default_profile,
                &self.session_kind,
            )
            .await?;

        let agent_id = self
            .identity
            .as_ref()
            .map(|i| i.agent_id.clone())
            .unwrap_or_else(|| "default".to_string());

        Ok(AgentHandle {
            session_id,
            agent_id,
            session_kind: self.session_kind,
            identity: self.identity,
            model_override: self.model_override,
            thinking: self.thinking,
            context_budget: self.context_budget,
            inherit_full_capabilities: self.inherit_full_capabilities,
            state_machine: self.state_machine,
        })
    }
}

/// Live handle to a configured Fero agent session.
#[derive(Clone)]
pub struct AgentHandle {
    pub session_id: Uuid,
    pub agent_id: String,
    pub session_kind: SessionKind,
    pub identity: Option<AgentIdentity>,
    pub model_override: Option<String>,
    pub thinking: ThinkingConfig,
    pub context_budget: ContextBudget,
    pub inherit_full_capabilities: bool,
    state_machine: AgentRuntime,
}

impl AgentHandle {
    pub async fn prompt(&self, prompt: &str) -> Result<()> {
        self.state_machine
            .submit_prompt_with_modality(
                self.session_id,
                &self.agent_id,
                prompt,
                InputModality::Text,
            )
            .await
    }

    pub async fn prompt_voice(&self, prompt: &str) -> Result<()> {
        self.state_machine
            .submit_prompt_with_modality(
                self.session_id,
                &self.agent_id,
                prompt,
                InputModality::Voice,
            )
            .await
    }

    pub fn state_machine(&self) -> &AgentRuntime {
        &self.state_machine
    }
}
