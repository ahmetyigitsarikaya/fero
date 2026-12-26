//! File watcher for `.fero/` and `.agent/` directories with debounced reindexing.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use notify::RecommendedWatcher;
use notify::RecursiveMode;
use notify::Watcher;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::bus::EventBus;
use crate::error::{CoreError, Result};
use crate::registry::CapabilityRegistry;

/// Paths that should never trigger a reindex.
const IGNORED_PATHS: &[&str] = &[
    ".fero/state",
    ".fero/AGENT.md",
    ".venv",
    "__pycache__",
    "node_modules",
    ".git",
    "target",
];

/// Paths that ARE watched (strict allowlist).
const WATCHED_PREFIXES: &[&str] = &[".fero/", ".agent/"];

/// File watcher that monitors `.fero/` and `.agent/` for capability changes.
pub struct CapabilityWatcher {
    _watcher: RecommendedWatcher,
    _debouncer_join: JoinHandle<()>,
    shutdown_tx: mpsc::Sender<()>,
}

impl CapabilityWatcher {
    /// Start watching the project's `.fero/` and `.agent/` directories.
    pub fn start(
        project_root: &Path,
        registry: Arc<CapabilityRegistry>,
        config: fero_protocol::WorkspaceConfig,
    ) -> Result<Self> {
        Self::start_with_bus(project_root, registry, config, None)
    }

    /// Start watching `.fero/` and `.agent/`, broadcasting `CapabilityIndexUpdated` on `bus` when changes are indexed.
    pub fn start_with_bus(
        project_root: &Path,
        registry: Arc<CapabilityRegistry>,
        config: fero_protocol::WorkspaceConfig,
        bus: Option<EventBus>,
    ) -> Result<Self> {
        let project_root = project_root.to_path_buf();
        let fero_dir = project_root.join(".fero");
        let agent_dir = project_root.join(".agent");

        // Ensure watched directories exist
        std::fs::create_dir_all(&fero_dir)?;
        std::fs::create_dir_all(&agent_dir)?;

        let (shutdown_tx, mut shutdown_rx) = mpsc::channel(1);
        let (event_tx, mut event_rx) = mpsc::channel::<Vec<notify::Event>>(100);

        // Create watcher with debouncing via channel
        let mut watcher: RecommendedWatcher = Watcher::new(
            move |res: notify::Result<notify::Event>| {
                if let Ok(event) = res {
                    let _ = event_tx.try_send(vec![event]);
                }
            },
            notify::Config::default().with_poll_interval(Duration::from_millis(500)),
        )
        .map_err(|e| CoreError::Config(format!("failed to create watcher: {e}")))?;

        // Watch .fero/ (excluding state/ and AGENT.md)
        watcher
            .watch(&fero_dir, RecursiveMode::Recursive)
            .map_err(|e| CoreError::Config(format!("failed to watch .fero: {e}")))?;

        // Watch .agent/ if it exists
        if agent_dir.exists() {
            watcher
                .watch(&agent_dir, RecursiveMode::Recursive)
                .map_err(|e| CoreError::Config(format!("failed to watch .agent: {e}")))?;
        }

        // Spawn debouncer task (simple 500ms debounce)
        let debouncer_join = tokio::spawn(async move {
            let mut pending_events = Vec::new();
            let mut interval = tokio::time::interval(Duration::from_millis(500));
            loop {
                tokio::select! {
                    _ = shutdown_rx.recv() => break,
                    _ = interval.tick() => {
                        if !pending_events.is_empty() {
                            // Process accumulated events
                            let events = std::mem::take(&mut pending_events);
                            if Self::should_reindex(&events, &project_root) {
                                info!("Capability changes detected, triggering reindex");
                                match registry.full_reindex(&config.project).await {
                                    Ok(counts) => {
                                        info!("Reindex complete: {} capabilities", counts.total);
                                        if let Some(ref bus) = bus {
                                            let _ = bus
                                                .emit(
                                                    None,
                                                    fero_protocol::DaemonEvent::CapabilityIndexUpdated {
                                                        total: counts.total,
                                                        skills: counts.skills,
                                                        python_tools: counts.python_tools,
                                                        mcp_tools: counts.mcp_tools,
                                                        slash_commands: counts.slash_commands,
                                                        automations: counts.automations,
                                                        agent_md_path: config.project.agent_md_path.clone(),
                                                    },
                                                )
                                                .await;
                                        }
                                    }
                                    Err(e) => {
                                        warn!("Reindex failed: {e}");
                                    }
                                }
                            }
                        }
                    }
                    event = event_rx.recv() => {
                        if let Some(events) = event {
                            pending_events.extend(events);
                        }
                    }
                }
            }
        });

        Ok(Self {
            _watcher: watcher,
            _debouncer_join: debouncer_join,
            shutdown_tx,
        })
    }

    /// Determine if any event should trigger a reindex.
    fn should_reindex(events: &[notify::Event], project_root: &Path) -> bool {
        let canonical_root = project_root
            .canonicalize()
            .unwrap_or_else(|_| project_root.to_path_buf());
        for event in events {
            for path in &event.paths {
                // Check if path is under project root (handle both raw and canonicalized roots on Windows)
                let rel_path = path
                    .strip_prefix(project_root)
                    .or_else(|_| path.strip_prefix(&canonical_root));
                let Ok(rel_path) = rel_path else {
                    continue;
                };
                let rel_str = rel_path.to_string_lossy().replace('\\', "/");

                // Skip ignored paths
                if IGNORED_PATHS
                    .iter()
                    .any(|ignored| rel_str.starts_with(ignored))
                {
                    debug!("Ignoring change to {}", rel_str);
                    continue;
                }

                // Only reindex if under watched prefixes
                if WATCHED_PREFIXES
                    .iter()
                    .any(|prefix| rel_str.starts_with(prefix))
                {
                    // Additional filtering: skip temp files
                    let file_name = rel_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if file_name.starts_with('.')
                        && !rel_str.ends_with("SKILL.md")
                        && !rel_str.ends_with(".toml")
                    {
                        continue;
                    }
                    // Skip backup/temp files
                    if file_name.ends_with(".tmp") || file_name.ends_with(".bak") {
                        continue;
                    }

                    debug!("Triggering reindex for {}", rel_str);
                    return true;
                }
            }
        }
        false
    }

    /// Stop the watcher.
    pub async fn stop(self) -> Result<()> {
        let _ = self.shutdown_tx.send(()).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::SqliteStore;
    use tempfile::TempDir;

    #[tokio::test]
    async fn watcher_ignores_state_and_agent_md() {
        let tmp = TempDir::new().unwrap();
        let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
        let registry = Arc::new(crate::registry::CapabilityRegistry::new(storage));
        let config = fero_protocol::WorkspaceConfig::zero_config(fero_protocol::ProjectMetadata {
            name: "test".into(),
            root: tmp.path().to_string_lossy().to_string(),
            markers: vec![],
            fero_dir: tmp.path().join(".fero").to_string_lossy().to_string(),
            agent_dir: tmp.path().join(".agent").to_string_lossy().to_string(),
            state_dir: tmp
                .path()
                .join(".fero")
                .join("state")
                .to_string_lossy()
                .to_string(),
            db_path: tmp
                .path()
                .join(".fero")
                .join("state")
                .join("fero.db")
                .to_string_lossy()
                .to_string(),
            daemon_file: tmp
                .path()
                .join(".fero")
                .join("state")
                .join("daemon.json")
                .to_string_lossy()
                .to_string(),
            agent_md_path: tmp
                .path()
                .join(".fero")
                .join("AGENT.md")
                .to_string_lossy()
                .to_string(),
        });

        // Create directories
        std::fs::create_dir_all(tmp.path().join(".fero").join("state")).unwrap();
        std::fs::create_dir_all(tmp.path().join(".fero").join("skills")).unwrap();

        let watcher = CapabilityWatcher::start(tmp.path(), registry, config).unwrap();

        // Create a skill file - should trigger reindex
        let skill_dir = tmp.path().join(".fero").join("skills").join("test-skill");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(skill_dir.join("SKILL.md"), "# Test Skill\n\nSummary").unwrap();

        // Wait a bit for debouncer
        tokio::time::sleep(Duration::from_millis(600)).await;

        // Create state file - should NOT trigger reindex
        std::fs::write(
            tmp.path().join(".fero").join("state").join("daemon.json"),
            "{}",
        )
        .unwrap();
        tokio::time::sleep(Duration::from_millis(600)).await;

        // Create AGENT.md - should NOT trigger reindex
        std::fs::write(tmp.path().join(".fero").join("AGENT.md"), "# Index").unwrap();
        tokio::time::sleep(Duration::from_millis(600)).await;

        watcher.stop().await.unwrap();
    }

    #[tokio::test]
    async fn watcher_detects_agent_dir_changes() {
        let tmp = TempDir::new().unwrap();
        let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
        let bus = EventBus::new(storage.clone());
        let mut rx = bus.subscribe();
        let registry = Arc::new(crate::registry::CapabilityRegistry::new(storage));
        let config = fero_protocol::WorkspaceConfig::zero_config(fero_protocol::ProjectMetadata {
            name: "test".into(),
            root: tmp.path().to_string_lossy().to_string(),
            markers: vec![],
            fero_dir: tmp.path().join(".fero").to_string_lossy().to_string(),
            agent_dir: tmp.path().join(".agent").to_string_lossy().to_string(),
            state_dir: tmp
                .path()
                .join(".fero")
                .join("state")
                .to_string_lossy()
                .to_string(),
            db_path: tmp
                .path()
                .join(".fero")
                .join("state")
                .join("fero.db")
                .to_string_lossy()
                .to_string(),
            daemon_file: tmp
                .path()
                .join(".fero")
                .join("state")
                .join("daemon.json")
                .to_string_lossy()
                .to_string(),
            agent_md_path: tmp
                .path()
                .join(".fero")
                .join("AGENT.md")
                .to_string_lossy()
                .to_string(),
        });

        std::fs::create_dir_all(tmp.path().join(".fero").join("state")).unwrap();
        std::fs::create_dir_all(tmp.path().join(".agent").join("skills")).unwrap();

        let watcher =
            CapabilityWatcher::start_with_bus(tmp.path(), registry.clone(), config, Some(bus))
                .unwrap();

        // Create a skill in .agent/ - should trigger reindex and broadcast CapabilityIndexUpdated
        let skill_dir = tmp
            .path()
            .join(".agent")
            .join("skills")
            .join("dynamic-skill");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: dynamic-skill\ndescription: Auto-detected dynamic skill\n---\n# Dynamic Skill\n",
        )
        .unwrap();

        let mut index_events = 0usize;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
                if matches!(
                    env.event,
                    fero_protocol::DaemonEvent::CapabilityIndexUpdated { .. }
                ) {
                    index_events += 1;
                    break;
                }
            }
        }
        assert!(
            index_events >= 1,
            "expected CapabilityIndexUpdated broadcast after dropping .agent/skills/dynamic-skill/SKILL.md"
        );

        let found = registry.search("dynamic-skill", 5).await.unwrap();
        assert!(
            found.iter().any(|c| c.name == "dynamic-skill"),
            "expected registry.search('dynamic-skill') to find the newly dropped skill"
        );

        // Wait one more debounce window to ensure AGENT.md write did NOT trigger an infinite reindex loop
        tokio::time::sleep(Duration::from_millis(800)).await;
        let mut extra_events = 0usize;
        while let Ok(env) = rx.try_recv() {
            if matches!(
                env.event,
                fero_protocol::DaemonEvent::CapabilityIndexUpdated { .. }
            ) {
                extra_events += 1;
            }
        }
        assert!(
            extra_events <= 1,
            "unexpected infinite reindex loop: {extra_events} extra events"
        );

        watcher.stop().await.unwrap();
    }
}
