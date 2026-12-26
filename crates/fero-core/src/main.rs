//! `fero-core` daemon binary entrypoint.

use anyhow::Context;
use clap::Parser;
use tokio::signal;
use tracing::{info, warn};
use tracing_subscriber::{fmt, EnvFilter};

use fero_core::config::resolve_zero_config;
use fero_core::error::Result;
use fero_core::Daemon;

#[derive(Parser, Debug)]
#[command(name = "fero-core", version, about = "Fero headless daemon")]
struct Args {
    /// Project root directory (defaults to auto-detect)
    #[arg(short = 'P', long, alias = "workspace")]
    project: Option<std::path::PathBuf>,

    /// WebSocket port (defaults to 47831 or ephemeral)
    #[arg(short, long)]
    port: Option<u16>,

    /// Run in foreground (don't daemonize)
    #[arg(short, long)]
    foreground: bool,

    /// Force offline mock LLM provider (for testing without a live endpoint)
    #[arg(long)]
    mock: bool,

    /// Log level (trace, debug, info, warn, error)
    #[arg(short, long, default_value = "info")]
    log_level: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    fero_core::telemetry::install_panic_hook("fero-core");
    let args = Args::parse();

    // Initialize tracing
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(&args.log_level));
    fmt().with_env_filter(filter).init();

    info!("Starting fero-core daemon...");

    // Resolve zero-config
    let mut config = resolve_zero_config(args.project)
        .await
        .context("failed to resolve zero-config")?;

    let force_mock = args.mock
        || std::env::var("FERO_MOCK")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
    if force_mock {
        config.providers = vec![fero_protocol::ProviderConfig::mock()];
        config.active_provider = Some("mock".into());
    }

    if let Some(port) = args.port {
        std::env::set_var("FERO_WS_PORT", port.to_string());
    } else if std::env::var("FERO_WS_PORT").is_err() {
        std::env::set_var("FERO_WS_PORT", "47831");
    }

    // Build and start daemon
    let daemon = Daemon::new(config.clone())
        .await
        .context("failed to initialize daemon")?;

    info!("Daemon initialized, starting transport...");

    // Handle shutdown signals without panicking
    let shutdown = async {
        let ctrl_c = async {
            if let Err(e) = signal::ctrl_c().await {
                warn!("failed to listen for ctrl-c: {e}");
                std::future::pending::<()>().await;
            }
        };
        #[cfg(unix)]
        let terminate = async {
            match signal::unix::signal(signal::unix::SignalKind::terminate()) {
                Ok(mut sig) => {
                    sig.recv().await;
                }
                Err(e) => {
                    warn!("failed to listen for SIGTERM: {e}");
                    std::future::pending::<()>().await;
                }
            }
        };
        #[cfg(not(unix))]
        let terminate = std::future::pending::<()>();

        tokio::select! {
            _ = ctrl_c => info!("Received Ctrl-C, shutting down..."),
            _ = terminate => info!("Received SIGTERM, shutting down..."),
        }
    };

    // Run daemon with graceful shutdown
    tokio::select! {
        _ = shutdown => {
            warn!("Shutdown signal received");
        }
        result = daemon.serve() => {
            if let Err(e) = result {
                warn!("Daemon serve error: {}", e);
            }
        }
    }

    if let Ok(bytes) = std::fs::read(&config.project.daemon_file) {
        if let Ok(state) = serde_json::from_slice::<fero_protocol::DaemonStateFile>(&bytes) {
            if state.pid == std::process::id() {
                std::fs::remove_file(&config.project.daemon_file).ok();
            }
        }
    }

    info!("fero-core daemon stopped");
    Ok(())
}
