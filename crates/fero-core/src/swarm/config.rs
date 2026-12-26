//! Swarm v2 configuration store with strict opt-in `multi_provider_routing` (default: false)
//! and atomic global TOML persistence.

use std::sync::{Arc, RwLock};

use fero_protocol::SwarmConfig;

use crate::error::Result;

/// Thread-safe runtime holder for `SwarmConfig`.
#[derive(Clone, Debug)]
pub struct SwarmConfigStore {
    inner: Arc<RwLock<SwarmConfig>>,
}

impl Default for SwarmConfigStore {
    fn default() -> Self {
        Self::new(SwarmConfig::default())
    }
}

impl SwarmConfigStore {
    pub fn new(config: SwarmConfig) -> Self {
        Self {
            inner: Arc::new(RwLock::new(config.sanitized())),
        }
    }

    pub fn get(&self) -> SwarmConfig {
        self.inner.read().map(|g| g.clone()).unwrap_or_default()
    }

    /// Update live config in memory without touching `~/.fero/config.toml` (useful in tests).
    pub fn update_in_memory(&self, next: SwarmConfig) -> SwarmConfig {
        let sanitized = next.sanitized();
        if let Ok(mut guard) = self.inner.write() {
            *guard = sanitized.clone();
        }
        sanitized
    }

    /// Update live config in memory and persist atomically to `~/.fero/config.toml`.
    pub fn update_and_persist(&self, next: SwarmConfig) -> Result<SwarmConfig> {
        let sanitized = next.sanitized();
        if let Ok(mut guard) = self.inner.write() {
            *guard = sanitized.clone();
        }
        if let Err(err) = persist_global_swarm_config(&sanitized) {
            tracing::warn!(error = %err, "failed to persist global [swarm] config");
        }
        Ok(sanitized)
    }
}

/// Persist `[swarm]` section into `~/.fero/config.toml` atomically.
pub fn persist_global_swarm_config(swarm: &SwarmConfig) -> anyhow::Result<std::path::PathBuf> {
    let (global_path, mut runtime) = crate::config::load_global_runtime_config()?;
    runtime.swarm = swarm.clone();
    runtime.max_parallel_agents = swarm.max_parallel_agents;
    let serialized = toml::to_string_pretty(&runtime)?;
    crate::config::atomic_write_string(&global_path, &serialized)?;
    Ok(global_path)
}
