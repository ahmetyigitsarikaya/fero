//! `fero-core` — headless daemon library.
//!
//! Public API for integration tests and the `fero-core` binary entrypoint.

pub mod agent;
pub mod ast;
pub mod automation;
pub mod browser;
pub mod bus;
pub mod checkpoint;
pub mod compaction;
pub mod completion_guard;
pub mod config;
pub mod context;
pub mod diagnostics;
pub mod error;
pub mod eval;
pub mod hooks;
pub mod input;
pub mod interaction;
pub mod llm;
pub mod mcp;
pub mod permission;
pub mod process_util;
pub mod projects;
pub mod registry;
pub mod sandbox;
pub mod state_machine;
pub mod storage;
pub mod swarm;
pub mod telemetry;
pub mod terminal;
pub mod tool_platform;
pub mod tools;
pub mod transport;
pub mod voice;
pub mod web_browse;
pub mod worktree;

use fero_protocol::{
    CapabilityCounts, CapabilityDescriptor, CapabilityKind, CapabilitySource, InputResponse,
    PermissionProfile, WorkspaceConfig,
};
use std::sync::Arc;

/// High-level daemon builder returned by `DaemonBuilder::build()`.
/// Wires storage, registry, event bus, sandbox, LLM router, transport and state machine.
pub struct Daemon {
    pub config: WorkspaceConfig,
    pub storage: Arc<storage::SqliteStore>,
    pub telemetry: Arc<telemetry::TelemetryLogger>,
    pub registry: registry::CapabilityRegistry,
    pub bus: bus::EventBus,
    pub blackboard: bus::Blackboard,
    pub hook_registry: hooks::HookRegistry,
    pub permission_gate: permission::PermissionGate,
    pub secret_vault: permission::SecretVault,
    pub sandbox: sandbox::UvToolRunner,
    pub llm_router: llm::ProviderRouter,
    pub ast_indexer: ast::AstIndexer,
    pub mcp_manager: mcp::McpManager,
    pub project_registry: projects::ProjectRegistry,
    pub worktree_manager: worktree::WorktreeManager,
    pub terminal_manager: terminal::TerminalManager,
    pub browser_manager: browser::BrowserManager,
    pub checkpoint_manager: checkpoint::CheckpointManager,
    pub lsp_manager: diagnostics::lsp_client::LspManager,
    pub voice_manager: voice::VoiceManager,
    pub interaction_manager: interaction::InteractionManager,
    pub swarm_coordinator: swarm::SwarmCoordinator,
    pub automation_engine: automation::AutomationEngine,
    pub state_machine: state_machine::AgentRuntime,
    pub transport: transport::TransportManager,
}

impl Daemon {
    /// Ergonomic library-style entry point (`core.agent()`) for launching configured
    /// main or integration agents sharing all `fero-core` subsystems.
    pub fn agent(&self) -> agent::AgentLaunchBuilder {
        agent::AgentLaunchBuilder::new(
            self.storage.clone(),
            self.state_machine.clone(),
            self.config.project.root.clone(),
            self.config.default_profile,
        )
    }
    /// Construct the daemon from a pre-resolved `WorkspaceConfig`.
    pub async fn new(config: WorkspaceConfig) -> Result<Self, crate::error::CoreError> {
        let storage = Arc::new(storage::SqliteStore::open(&config.project.db_path).await?);
        let telemetry = Arc::new(telemetry::TelemetryLogger::for_workspace(
            std::path::Path::new(&config.project.state_dir),
        ));
        telemetry::set_global_logger(telemetry.clone());
        let registry = registry::CapabilityRegistry::new(storage.clone());
        let bus = bus::EventBus::new(storage.clone());
        let blackboard = bus::Blackboard::new(storage.clone());
        let hook_registry = hooks::HookRegistry::default();
        let permission_gate = permission::PermissionGate::new(config.default_profile)
            .with_permissions_file(std::path::Path::new(&config.project.fero_dir));
        let secret_vault = permission::SecretVault::new();
        let sandbox = sandbox::UvToolRunner::new(config.tool_timeout_secs)
            .with_secret_vault(secret_vault.clone());
        let llm_router = llm::ProviderRouter::new(&config)?;
        let ast_indexer = ast::AstIndexer::new();
        let mcp_manager = mcp::McpManager::new(
            config.project.clone(),
            storage.clone(),
            registry.clone(),
            secret_vault.clone(),
        );
        let project_registry = projects::ProjectRegistry::default_registry()?;
        let worktree_manager = worktree::WorktreeManager::new(
            std::path::Path::new(&config.project.root),
            std::path::Path::new(&config.project.state_dir),
        );
        let terminal_manager = terminal::TerminalManager::new(
            std::path::PathBuf::from(&config.project.root),
            bus.clone(),
            secret_vault.clone(),
        );
        let browser_manager = browser::BrowserManager::new(
            std::path::PathBuf::from(&config.project.root),
            bus.clone(),
        );
        let checkpoint_manager = checkpoint::CheckpointManager::new(
            std::path::PathBuf::from(&config.project.root),
            std::path::PathBuf::from(&config.project.state_dir),
        );
        let lsp_manager = diagnostics::lsp_client::LspManager::new();
        let voice_manager = voice::VoiceManager::new(config.voice.clone(), bus.clone());
        let interaction_manager =
            interaction::InteractionManager::new(config.interaction.clone(), bus.clone());
        let swarm_coordinator = swarm::SwarmCoordinator::new(
            config.clone(),
            storage.clone(),
            bus.clone(),
            hook_registry.clone(),
            permission_gate.clone(),
            secret_vault.clone(),
            sandbox.clone(),
            llm_router.clone(),
            registry.clone(),
            blackboard.clone(),
            worktree_manager.clone(),
        )
        .with_ast_indexer(ast_indexer.clone())
        .with_mcp_manager(mcp_manager.clone())
        .with_browser_manager(browser_manager.clone())
        .with_interaction_manager(interaction_manager.clone());
        let automation_engine = automation::AutomationEngine::new(
            config.clone(),
            storage.clone(),
            bus.clone(),
            hook_registry.clone(),
            secret_vault.clone(),
            sandbox.clone(),
            llm_router.clone(),
            registry.clone(),
            blackboard.clone(),
        );
        let state_machine = state_machine::AgentRuntime::new(
            config.clone(),
            storage.clone(),
            bus.clone(),
            hook_registry.clone(),
            permission_gate.clone(),
            secret_vault.clone(),
            sandbox.clone(),
            llm_router.clone(),
            registry.clone(),
            blackboard.clone(),
        )
        .with_ast_indexer(ast_indexer.clone())
        .with_mcp_manager(mcp_manager.clone())
        .with_terminal_manager(terminal_manager.clone())
        .with_browser_manager(browser_manager.clone())
        .with_checkpoint_manager(checkpoint_manager.clone())
        .with_lsp_manager(lsp_manager.clone())
        .with_voice_manager(voice_manager.clone())
        .with_interaction_manager(interaction_manager.clone());
        let swarm_coordinator =
            swarm_coordinator.with_pending_inputs(state_machine.pending_inputs());
        let state_machine = state_machine.with_swarm_coordinator(swarm_coordinator.clone());
        let transport = transport::TransportManager::new(config.clone());

        Ok(Self {
            config,
            storage,
            telemetry,
            registry,
            bus,
            blackboard,
            hook_registry,
            permission_gate,
            secret_vault,
            sandbox,
            llm_router,
            ast_indexer,
            mcp_manager,
            project_registry,
            worktree_manager,
            terminal_manager,
            browser_manager,
            checkpoint_manager,
            lsp_manager,
            voice_manager,
            interaction_manager,
            swarm_coordinator,
            automation_engine,
            state_machine,
            transport,
        })
    }

    /// Start the WebSocket + IPC servers and background tasks.
    /// Build a `TransportComponents` clone for direct RPC dispatch (e.g., integration tests).
    pub fn transport_components(&self) -> transport::TransportComponents {
        transport::TransportComponents {
            config: self.config.clone(),
            storage: self.storage.clone(),
            telemetry: self.telemetry.clone(),
            registry: self.registry.clone(),
            bus: self.bus.clone(),
            permission_gate: self.permission_gate.clone(),
            sandbox: self.sandbox.clone(),
            llm_router: self.llm_router.clone(),
            state_machine: self.state_machine.clone(),
            secret_vault: self.secret_vault.clone(),
            blackboard: self.blackboard.clone(),
            ast_indexer: self.ast_indexer.clone(),
            mcp_manager: self.mcp_manager.clone(),
            project_registry: self.project_registry.clone(),
            worktree_manager: self.worktree_manager.clone(),
            terminal_manager: self.terminal_manager.clone(),
            browser_manager: self.browser_manager.clone(),
            checkpoint_manager: self.checkpoint_manager.clone(),
            voice_manager: self.voice_manager.clone(),
            interaction_manager: self.interaction_manager.clone(),
            swarm_coordinator: self.swarm_coordinator.clone(),
            automation_engine: self.automation_engine.clone(),
        }
    }

    /// Build a registered JSON-RPC dispatcher for this daemon instance.
    pub fn build_dispatcher(&self) -> Arc<transport::handler::JsonRpcDispatcher> {
        let components = self.transport_components();
        self.transport.build_dispatcher(&components)
    }

    pub async fn serve(self) -> Result<(), crate::error::CoreError> {
        let mut transport = self.transport;
        let components = transport::TransportComponents {
            config: self.config,
            storage: self.storage.clone(),
            telemetry: self.telemetry.clone(),
            registry: self.registry,
            bus: self.bus,
            permission_gate: self.permission_gate,
            sandbox: self.sandbox,
            llm_router: self.llm_router,
            state_machine: self.state_machine,
            secret_vault: self.secret_vault,
            blackboard: self.blackboard,
            ast_indexer: self.ast_indexer,
            mcp_manager: self.mcp_manager,
            project_registry: self.project_registry,
            worktree_manager: self.worktree_manager,
            terminal_manager: self.terminal_manager,
            browser_manager: self.browser_manager,
            checkpoint_manager: self.checkpoint_manager,
            voice_manager: self.voice_manager,
            interaction_manager: self.interaction_manager,
            swarm_coordinator: self.swarm_coordinator,
            automation_engine: self.automation_engine,
        };
        transport.run_with_components(components).await
    }

    /// Re-scan `.fero/` and `.agent/`, update FTS5, regenerate `AGENT.md`.
    pub async fn reindex(&self) -> Result<CapabilityCounts, crate::error::CoreError> {
        self.registry.full_reindex(&self.config.project).await
    }

    /// List indexed capabilities (optionally filtered).
    pub async fn list_capabilities(
        &self,
        kind: Option<CapabilityKind>,
        source: Option<CapabilitySource>,
    ) -> Result<Vec<CapabilityDescriptor>, crate::error::CoreError> {
        self.registry.list(kind, source).await
    }

    /// FTS5 search across capabilities.
    pub async fn search_capabilities(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<CapabilityDescriptor>, crate::error::CoreError> {
        self.registry.search(query, limit).await
    }

    /// Load full skill markdown + sibling resources.
    pub async fn load_skill(
        &self,
        name: &str,
    ) -> Result<Option<registry::LoadedSkill>, crate::error::CoreError> {
        self.registry.load_skill(name).await
    }

    /// Submit a user prompt into the agent state machine.
    pub async fn agent_prompt(
        &self,
        session_id: uuid::Uuid,
        agent_id: &str,
        prompt: &str,
    ) -> Result<(), crate::error::CoreError> {
        self.state_machine
            .submit_prompt(session_id, agent_id, prompt)
            .await
    }

    /// Resolve a pending `InputRequest` from any client.
    pub async fn respond_input(
        &self,
        response: InputResponse,
    ) -> Result<(), crate::error::CoreError> {
        self.state_machine.resolve_input(response).await
    }

    /// Get or set the active permission profile.
    pub fn get_profile(&self) -> PermissionProfile {
        self.permission_gate.current_profile()
    }

    pub fn set_profile(&self, profile: PermissionProfile) -> Result<(), crate::error::CoreError> {
        self.permission_gate.set_profile(profile);
        Ok(())
    }
}

/// Zero-config constructor used by the `fero-core` binary and `fero-tui` bootstrap.
pub async fn bootstrap(
    project_root: Option<std::path::PathBuf>,
) -> Result<Daemon, crate::error::CoreError> {
    let config = config::resolve_zero_config(project_root).await?;
    Daemon::new(config).await
}
