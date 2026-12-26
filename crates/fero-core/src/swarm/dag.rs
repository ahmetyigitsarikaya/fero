//! DAG validator & topological planner for Swarm v2 subagent batches:
//! - Duplicate task ID/name rejection
//! - Missing `depends_on` / `share_worktree_of` reference checks
//! - Kahn's algorithm cycle detection (rejects cycles BEFORE creating any worktree)
//! - Automatic implicit dependency insertion for `share_worktree_of`

use std::collections::{HashMap, HashSet, VecDeque};

use crate::error::{CoreError, Result};

/// Minimal node descriptor for DAG validation.
#[derive(Debug, Clone)]
pub struct DagNodeSpec {
    pub id: String,
    pub depends_on: Vec<String>,
    pub share_worktree_of: Option<String>,
}

/// Validated DAG with normalized dependencies and topological execution order.
#[derive(Debug, Clone)]
pub struct ValidatedDag {
    pub order: Vec<String>,
    /// Effective dependencies per node (includes implicit `share_worktree_of` edge).
    pub effective_deps: HashMap<String, Vec<String>>,
    /// Reverse edges: `upstream -> downstream dependents` for instant failure cascade.
    pub dependents: HashMap<String, Vec<String>>,
}

/// Validate a batch of subagent tasks and return topological order + dependency maps.
pub fn validate_dag(nodes: &[DagNodeSpec]) -> Result<ValidatedDag> {
    if nodes.is_empty() {
        return Ok(ValidatedDag {
            order: Vec::new(),
            effective_deps: HashMap::new(),
            dependents: HashMap::new(),
        });
    }

    let mut seen: HashSet<String> = HashSet::with_capacity(nodes.len());
    for n in nodes {
        let id = n.id.trim();
        if id.is_empty() {
            return Err(CoreError::InvalidParams(
                "swarm task name/id cannot be empty".into(),
            ));
        }
        if !seen.insert(id.to_string()) {
            return Err(CoreError::InvalidParams(format!(
                "duplicate swarm task id/name '{id}'"
            )));
        }
    }

    let mut effective_deps: HashMap<String, Vec<String>> = HashMap::new();
    let mut dependents: HashMap<String, Vec<String>> = HashMap::new();
    let mut in_degree: HashMap<String, usize> = HashMap::new();

    for n in nodes {
        in_degree.insert(n.id.clone(), 0);
        dependents.entry(n.id.clone()).or_default();
    }

    for n in nodes {
        let mut deps: Vec<String> = Vec::new();
        for d in &n.depends_on {
            if !seen.contains(d) {
                return Err(CoreError::InvalidParams(format!(
                    "task '{}' depends_on unknown task '{d}'",
                    n.id
                )));
            }
            if d == &n.id {
                return Err(CoreError::InvalidParams(format!(
                    "task '{}' cannot depend on itself",
                    n.id
                )));
            }
            if !deps.contains(d) {
                deps.push(d.clone());
            }
        }
        if let Some(ref sw) = n.share_worktree_of {
            if !seen.contains(sw) {
                return Err(CoreError::InvalidParams(format!(
                    "task '{}' share_worktree_of unknown task '{sw}'",
                    n.id
                )));
            }
            if sw == &n.id {
                return Err(CoreError::InvalidParams(format!(
                    "task '{}' cannot share_worktree_of itself",
                    n.id
                )));
            }
            // Implicitly serialize after the worktree owner finishes its writes
            if !deps.contains(sw) {
                deps.push(sw.clone());
            }
        }

        for d in &deps {
            dependents.entry(d.clone()).or_default().push(n.id.clone());
            if let Some(deg) = in_degree.get_mut(&n.id) {
                *deg += 1;
            }
        }
        effective_deps.insert(n.id.clone(), deps);
    }

    // Kahn's topological sort
    let mut queue: VecDeque<String> = nodes
        .iter()
        .filter(|n| in_degree.get(&n.id).copied().unwrap_or(0) == 0)
        .map(|n| n.id.clone())
        .collect();
    let mut order = Vec::with_capacity(nodes.len());

    while let Some(curr) = queue.pop_front() {
        order.push(curr.clone());
        if let Some(children) = dependents.get(&curr) {
            for child in children {
                if let Some(deg) = in_degree.get_mut(child) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        queue.push_back(child.clone());
                    }
                }
            }
        }
    }

    if order.len() != nodes.len() {
        let cycle_nodes: Vec<String> = nodes
            .iter()
            .filter(|n| in_degree.get(&n.id).copied().unwrap_or(0) > 0)
            .map(|n| n.id.clone())
            .collect();
        return Err(CoreError::InvalidParams(format!(
            "cyclic dependency detected in swarm DAG involving: {}",
            cycle_nodes.join(", ")
        )));
    }

    Ok(ValidatedDag {
        order,
        effective_deps,
        dependents,
    })
}

/// Collect all transitive downstream dependents of `failed_id` for immediate failure cascade.
pub fn collect_transitive_dependents(dag: &ValidatedDag, failed_id: &str) -> Vec<String> {
    let mut visited = HashSet::new();
    let mut stack = vec![failed_id.to_string()];
    let mut out = Vec::new();
    while let Some(curr) = stack.pop() {
        if let Some(children) = dag.dependents.get(&curr) {
            for child in children {
                if visited.insert(child.clone()) {
                    out.push(child.clone());
                    stack.push(child.clone());
                }
            }
        }
    }
    out
}
