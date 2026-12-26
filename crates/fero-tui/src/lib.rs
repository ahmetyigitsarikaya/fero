//! Fero CLI entrypoint, thin WebSocket client, and interactive `ratatui` TUI.

pub mod client;
pub mod ui;

use clap::{Parser, Subcommand, ValueEnum};

pub use ui::{
    App, ModalState, ModelPickerEntry, ModelPickerState, SlashCommand, StreamItem, ToolCallStatus,
};

/// Fero CLI.
#[derive(Parser, Debug)]
#[command(name = "fero", version, about = "Local-first autonomous coding engine")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Start the daemon in foreground mode
    Daemon {
        #[arg(short, long, default_value = "47831")]
        port: u16,
        /// Force offline mock LLM provider
        #[arg(long)]
        mock: bool,
    },
    /// Launch the daemon (if needed) + interactive thin terminal client
    Up {
        #[arg(short, long, value_enum, default_value = "dev")]
        profile: Profile,
        /// Force offline mock LLM provider when auto-spawning the daemon
        #[arg(long)]
        mock: bool,
    },
    /// Shorthand for `up --profile turbo`
    Turbo {
        /// Force offline mock LLM provider when auto-spawning the daemon
        #[arg(long)]
        mock: bool,
    },
    /// Stop the running workspace daemon cleanly
    Stop,
    /// Run a headless one-shot prompt against the daemon (auto-spawns if needed)
    Run {
        /// Prompt text to send to the agent
        prompt: String,
        /// Optional permission profile override
        #[arg(short, long, value_enum)]
        profile: Option<Profile>,
        /// Force offline mock LLM provider when auto-spawning the daemon
        #[arg(long)]
        mock: bool,
        /// Reuse an existing session UUID
        #[arg(long)]
        session: Option<String>,
    },
    /// Re-scan capabilities and regenerate .fero/AGENT.md
    Index,
    /// Print daemon/workspace health
    Status,
    /// Switch the permission profile
    Profile { profile: Profile },
    /// Manage `.fero/config.toml`
    Config {
        #[command(subcommand)]
        command: ConfigCommands,
    },
    /// Manage global registered projects (`~/.fero/projects.json`)
    Project {
        #[command(subcommand)]
        command: ProjectCommands,
    },
    /// Watch workspace and tail live automation/event stream
    Watch {
        #[arg(short, long, value_enum)]
        profile: Option<Profile>,
        #[arg(long)]
        mock: bool,
    },
    /// Manage or trigger zero-token automation rules
    Automation {
        #[command(subcommand)]
        command: AutomationCommands,
    },
    /// Manage LLM providers (list, add, test, use, remove)
    Provider {
        #[command(subcommand)]
        command: ProviderCommands,
    },
    /// List or hot-switch active LLM models
    Model {
        #[command(subcommand)]
        command: ModelCommands,
    },
    /// Set reasoning/thinking effort level (off, low, medium, high)
    Think {
        /// Target think level: off | low | medium | high
        level: String,
    },
    /// Inspect structured daemon JSONL logs
    Logs {
        /// Number of recent entries to display
        #[arg(long, default_value = "50")]
        tail: usize,
        /// Optional level filter (info, warn, error)
        #[arg(long)]
        level: Option<String>,
        /// Follow new log lines continuously
        #[arg(long)]
        follow: bool,
    },
    /// Run a full diagnostic health check across OS, tools, daemon, providers, capabilities, and logs
    Doctor,
    /// Manage declarative specialist subagent profiles
    Agents {
        #[command(subcommand)]
        command: AgentsCommands,
    },
    /// Inspect and configure Swarm v2 multi-agent routing, model pool, and active runs
    Swarm {
        #[command(subcommand)]
        command: SwarmCommands,
    },
    /// Replay JSONL traces, run live benchmark suite, or compare two traces side-by-side
    Eval {
        /// Path to a Fero JSONL trace file (defaults to latest `.fero/state/logs/fero-*.jsonl`)
        #[arg(long)]
        trace: Option<std::path::PathBuf>,
        /// List the built-in benchmark evaluation suite
        #[arg(long)]
        list: bool,
        /// Execute the built-in benchmark suite in isolated temp workspaces
        #[arg(long)]
        run: bool,
        /// Optional benchmark case ID filter for `--run` (e.g. `minilink-api`)
        #[arg(long)]
        case: Option<String>,
        /// Optional provider override for `--run`
        #[arg(long)]
        provider: Option<String>,
        /// Optional model override for `--run`
        #[arg(long)]
        model: Option<String>,
        /// Use offline mock LLM provider for `--run`
        #[arg(long)]
        mock: bool,
        /// Compare two JSONL trace files side-by-side (`--compare <traceA> --compare <traceB>`)
        #[arg(long, num_args = 2, value_names = ["TRACE_A", "TRACE_B"])]
        compare: Option<Vec<std::path::PathBuf>>,
    },
    /// Run a Python tool directly via uv isolation
    TestTool {
        path: std::path::PathBuf,
        #[arg(short, long, default_value = "{}")]
        args: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum ConfigCommands {
    /// Create `.fero/config.toml`
    Init {
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum ProjectCommands {
    /// Register a workspace directory in global project memory
    Add {
        /// Directory path (defaults to current directory)
        path: Option<std::path::PathBuf>,
        /// Optional unique alias
        #[arg(long)]
        name: Option<String>,
        /// Default permission profile for this project
        #[arg(short, long, value_enum)]
        profile: Option<Profile>,
    },
    /// List registered projects
    List,
    /// Open a registered project in the interactive TUI
    Open {
        name_or_id: String,
        #[arg(short, long, value_enum)]
        profile: Option<Profile>,
        #[arg(long)]
        mock: bool,
    },
    /// Run a headless one-shot prompt inside a registered project
    Run {
        name_or_id: String,
        prompt: String,
        #[arg(short, long, value_enum)]
        profile: Option<Profile>,
        #[arg(long)]
        mock: bool,
    },
    /// Remove a project from global project memory (does not delete files on disk)
    Remove { name_or_id: String },
}

#[derive(Subcommand, Debug)]
pub enum AutomationCommands {
    /// List automation rules and circuit-breaker status
    List,
    /// Manually trigger an automation rule
    Trigger {
        name: String,
        #[arg(long)]
        bypass_cooldown: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum ProviderCommands {
    /// List configured providers and built-in presets
    List,
    /// Add or update a provider configuration
    Add {
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "openai_compat")]
        kind: String,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        model: String,
        #[arg(long)]
        api_key_env: Option<String>,
        #[arg(long)]
        api_key: Option<String>,
        #[arg(long)]
        fallback: Option<String>,
    },
    /// Test connectivity, latency, and model discovery for a provider
    Test { name: String },
    /// Switch active provider (and optional model)
    Use { name: String, model: Option<String> },
    /// Remove a configured provider
    Remove { name: String },
}

#[derive(Subcommand, Debug)]
pub enum ModelCommands {
    /// List configured or live-discovered models
    List {
        /// Optional provider name to live-discover models from
        #[arg(long)]
        provider: Option<String>,
    },
    /// Hot-switch active model (`<provider>/<model>`)
    Use {
        /// Provider and model in `provider/model` format
        spec: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum AgentsCommands {
    /// List all built-in, project, and global specialist agent profiles
    List,
}

#[derive(Subcommand, Debug)]
pub enum SwarmCommands {
    /// Toggle opt-in multi-provider subagent routing (`on` | `off`)
    Routing {
        /// `on` or `off`
        state: String,
    },
    /// Set allowed providers for opt-in routing (`provider1,provider2` or `all`)
    Allow {
        /// Comma-separated provider IDs, or `all` to allow all configured providers
        providers: String,
    },
    /// Show the live ModelPool table with cost tiers, tags, and circuit-breaker states
    Pool,
    /// Show active and recent subagent runs, models, failovers, tokens, and worktrees
    Status,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Safe,
    Dev,
    Turbo,
}

impl Profile {
    pub fn as_str(&self) -> &'static str {
        match self {
            Profile::Safe => "safe",
            Profile::Dev => "dev",
            Profile::Turbo => "turbo",
        }
    }
}
