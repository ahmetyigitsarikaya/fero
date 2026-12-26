//! Disjoint File Lease manager with RAII `AgentLeaseScope` guard and Windows case-folding.
//! Guarantees zero leaked file locks on drop/cancel/timeout and blocks sibling write collisions.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, RwLock};

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct LeaseConflict {
    pub file: String,
    pub owner_agent_id: String,
    pub owner_role: String,
}

#[derive(Debug, Clone)]
struct LeaseEntry {
    owner_agent_id: String,
    owner_role: String,
}

/// Thread-safe disjoint file lease table (`std::sync::RwLock`, never held across `.await`).
#[derive(Clone, Default)]
pub struct FileLeaseManager {
    leases: Arc<RwLock<HashMap<String, LeaseEntry>>>,
}

impl FileLeaseManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Normalize a workspace-relative path cleanly, applying ASCII case-folding on Windows
    /// so `src/App.tsx` and `SRC\app.tsx` map to the exact same lease key.
    pub fn normalize_key(workspace: &Path, rel_path: &str) -> String {
        let joined = workspace.join(rel_path);
        let raw = joined.to_string_lossy().replace('\\', "/");
        let stripped = raw.strip_prefix("//?/").unwrap_or(&raw);
        #[cfg(windows)]
        {
            stripped.to_ascii_lowercase()
        }
        #[cfg(not(windows))]
        {
            stripped.to_string()
        }
    }

    /// Create an RAII scope bound to one subagent; dropping the scope releases all its leases.
    pub fn scope(&self, agent_id: impl Into<String>, role: impl Into<String>) -> AgentLeaseScope {
        AgentLeaseScope {
            manager: self.clone(),
            agent_id: agent_id.into(),
            role: role.into(),
            held: RwLock::new(HashSet::new()),
        }
    }

    /// Acquire or verify ownership of a file lease for `(agent_id, role)`.
    pub fn acquire(
        &self,
        workspace: &Path,
        rel_path: &str,
        agent_id: &str,
        role: &str,
    ) -> std::result::Result<String, LeaseConflict> {
        let key = Self::normalize_key(workspace, rel_path);
        if let Ok(mut guard) = self.leases.write() {
            if let Some(existing) = guard.get(&key) {
                if existing.owner_agent_id != agent_id {
                    return Err(LeaseConflict {
                        file: rel_path.to_string(),
                        owner_agent_id: existing.owner_agent_id.clone(),
                        owner_role: existing.owner_role.clone(),
                    });
                }
                return Ok(key);
            }
            guard.insert(
                key.clone(),
                LeaseEntry {
                    owner_agent_id: agent_id.to_string(),
                    owner_role: role.to_string(),
                },
            );
        }
        Ok(key)
    }

    /// Release all leases owned by `agent_id`.
    pub fn release_agent(&self, agent_id: &str) {
        if let Ok(mut guard) = self.leases.write() {
            guard.retain(|_, v| v.owner_agent_id != agent_id);
        }
    }
}

/// RAII lease scope that automatically releases all leases held by a subagent on `Drop`.
pub struct AgentLeaseScope {
    manager: FileLeaseManager,
    agent_id: String,
    role: String,
    held: RwLock<HashSet<String>>,
}

impl AgentLeaseScope {
    pub fn acquire(
        &self,
        workspace: &Path,
        rel_path: &str,
    ) -> std::result::Result<(), LeaseConflict> {
        let key = self
            .manager
            .acquire(workspace, rel_path, &self.agent_id, &self.role)?;
        if let Ok(mut g) = self.held.write() {
            g.insert(key);
        }
        Ok(())
    }

    pub fn held_count(&self) -> usize {
        self.held.read().map(|g| g.len()).unwrap_or(0)
    }
}

impl Drop for AgentLeaseScope {
    fn drop(&mut self) {
        self.manager.release_agent(&self.agent_id);
    }
}
