//! Plan Mode <-> Swarm v2 Bridge:
//! - Complexity classification (`Direct` vs `AutoPlan`)
//! - Structured `PlanDocument` validation (goal, tasks, unique IDs, valid roles, acyclic DAG)
//! - Checklist conversion (`PlanDocument` -> `Vec<TaskChecklistItem>`)
//! - Wave scheduling (`ready_wave_tasks`)
//! - Worker contract prompt builder (shared `ContractSpec`, `owned_paths`, `acceptance_criteria`)
//! - Per-role model route parsing (`SwarmConfig::role_models`)

use std::collections::{HashMap, HashSet};

use fero_protocol::{PlanDocument, PlanTaskSpec, SwarmConfig, TaskChecklistItem};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::swarm::dag::{validate_dag, DagNodeSpec};

/// Valid specialist roles allowed inside a structured `PlanDocument`.
pub const VALID_PLAN_ROLES: &[&str] = &[
    "backend",
    "frontend",
    "tester",
    "verify",
    "architect",
    "coder",
    "reviewer",
    "explorer",
    "researcher",
];

/// Classification of a user prompt into direct execution vs. structured planning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanComplexity {
    Direct,
    AutoPlan,
}

impl PlanComplexity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::AutoPlan => "auto_plan",
        }
    }
}

/// Classify whether a prompt should execute directly (`Direct`) or enter structured planning (`AutoPlan`).
///
/// - Simple Q&A, 1-file edits, or 1-command requests -> `Direct`
/// - Multi-layer, multi-file, end-to-end, or explicit plan/swarm requests -> `AutoPlan`
pub fn classify_complexity(prompt: &str) -> PlanComplexity {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return PlanComplexity::Direct;
    }

    let lower = trimmed.to_ascii_lowercase();

    // Explicit plan or swarm triggers always enter AutoPlan.
    let explicit_plan_triggers = [
        "/plan",
        "/swarm",
        "create a plan",
        "make a plan",
        "write a plan",
        "plan this",
        "implementation plan",
        "use swarm",
        "spawn subagent",
        "parallel agents",
        "multi-agent",
    ];
    if explicit_plan_triggers.iter().any(|kw| lower.contains(kw)) {
        return PlanComplexity::AutoPlan;
    }

    // Multi-layer / end-to-end / multi-file architecture signals.
    let multi_layer_signals = [
        "end-to-end",
        "end to end",
        "full-stack",
        "fullstack",
        "full stack",
        "frontend and backend",
        "backend and frontend",
        "api and ui",
        "ui and api",
        "database and api",
        "schema and ui",
        "multiple files",
        "across the codebase",
        "across multiple",
        "architect and implement",
        "build a web app",
        "build an app",
        "from scratch",
    ];
    if multi_layer_signals.iter().any(|kw| lower.contains(kw)) {
        return PlanComplexity::AutoPlan;
    }

    // Multiple numbered steps or bullet points (>= 3) indicate a multi-step plan.
    let structured_lines = lower
        .lines()
        .map(str::trim_start)
        .filter(|l| {
            l.starts_with("- ")
                || l.starts_with("* ")
                || l.starts_with("1.")
                || l.starts_with("2.")
                || l.starts_with("3.")
        })
        .count();
    if structured_lines >= 3 {
        return PlanComplexity::AutoPlan;
    }

    // Multiple distinct layer mentions (e.g. backend + frontend + tests) in one prompt.
    let layer_hits = [
        lower.contains("backend") || lower.contains("server") || lower.contains("endpoint"),
        lower.contains("frontend") || lower.contains("ui") || lower.contains("component"),
        lower.contains("database") || lower.contains("schema") || lower.contains("migration"),
        lower.contains("test") || lower.contains("e2e") || lower.contains("integration"),
    ]
    .into_iter()
    .filter(|&hit| hit)
    .count();
    if layer_hits >= 3 {
        return PlanComplexity::AutoPlan;
    }

    // Simple Q&A, 1-command, or 1-file edit requests stay Direct.
    let direct_question_prefixes = [
        "what ",
        "why ",
        "how ",
        "where ",
        "when ",
        "who ",
        "which ",
        "is ",
        "are ",
        "can ",
        "does ",
        "do ",
        "explain ",
        "summarize ",
        "show ",
        "list ",
        "run ",
        "check ",
    ];
    if direct_question_prefixes
        .iter()
        .any(|p| lower.starts_with(p))
        && lower.len() < 240
    {
        return PlanComplexity::Direct;
    }

    PlanComplexity::Direct
}

/// Validate a structured `PlanDocument` before persistence or Swarm dispatch.
///
/// Checks:
/// - non-empty `goal` and `tasks`
/// - non-empty, unique task IDs and non-empty titles
/// - valid specialist roles
/// - valid `depends_on` references and acyclic DAG (via Kahn's algorithm)
pub fn validate_plan_document(plan: &PlanDocument) -> Result<()> {
    if plan.goal.trim().is_empty() {
        return Err(CoreError::InvalidParams("plan goal cannot be empty".into()));
    }
    if plan.tasks.is_empty() {
        return Err(CoreError::InvalidParams(
            "plan must contain at least one task".into(),
        ));
    }

    let mut seen_ids = HashSet::with_capacity(plan.tasks.len());
    for task in &plan.tasks {
        let id = task.id.trim();
        if id.is_empty() {
            return Err(CoreError::InvalidParams(
                "plan task id cannot be empty".into(),
            ));
        }
        if !seen_ids.insert(id.to_string()) {
            return Err(CoreError::InvalidParams(format!(
                "duplicate plan task id '{id}'"
            )));
        }
        if task.title.trim().is_empty() {
            return Err(CoreError::InvalidParams(format!(
                "plan task '{id}' title cannot be empty"
            )));
        }
        let role_norm =
            crate::swarm::profiles::normalize_role_alias(&task.role).to_ascii_lowercase();
        if !VALID_PLAN_ROLES.contains(&role_norm.as_str()) {
            return Err(CoreError::InvalidParams(format!(
                "plan task '{id}' has invalid role '{}'; expected one of: {}",
                task.role,
                VALID_PLAN_ROLES.join(", ")
            )));
        }
    }

    let dag_nodes: Vec<DagNodeSpec> = plan
        .tasks
        .iter()
        .map(|t| DagNodeSpec {
            id: t.id.trim().to_string(),
            depends_on: t.depends_on.iter().map(|d| d.trim().to_string()).collect(),
            share_worktree_of: None,
        })
        .collect();
    validate_dag(&dag_nodes)?;

    Ok(())
}

/// Convert `plan.tasks` into live session `TaskChecklistItem`s.
pub fn plan_to_checklist(plan: &PlanDocument) -> Vec<TaskChecklistItem> {
    plan.tasks
        .iter()
        .map(|t| TaskChecklistItem {
            id: t.id.clone(),
            title: t.title.clone(),
            status: t.status.clone(),
        })
        .collect()
}

/// Return tasks whose status is `"pending"` and all `depends_on` tasks are `"completed"`.
///
/// When `ready_wave_tasks(plan).len() >= 2` and `swarm.enabled && swarm.auto_activate_on_plan`,
/// `SwarmCoordinator` can auto-dispatch the wave in parallel.
pub fn ready_wave_tasks(plan: &PlanDocument) -> Vec<&PlanTaskSpec> {
    let status_by_id: HashMap<&str, &str> = plan
        .tasks
        .iter()
        .map(|t| (t.id.trim(), t.status.trim()))
        .collect();

    plan.tasks
        .iter()
        .filter(|t| t.status.trim().eq_ignore_ascii_case("pending"))
        .filter(|t| {
            t.depends_on.iter().all(|dep| {
                status_by_id
                    .get(dep.trim())
                    .map(|st| st.eq_ignore_ascii_case("completed"))
                    .unwrap_or(false)
            })
        })
        .collect()
}

/// Build the worker prompt for a `PlanTaskSpec`, injecting the shared `PlanDocument::contract`,
/// `task.owned_paths`, and `task.acceptance_criteria`.
pub fn build_worker_contract_prompt(plan: &PlanDocument, task: &PlanTaskSpec) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "## Plan Task: {} ({})\n",
        task.title.trim(),
        task.id.trim()
    ));
    out.push_str(&format!("Role: `{}`\n", task.role.trim()));
    out.push_str(&format!("Overall Goal: {}\n\n", plan.goal.trim()));

    let c = &plan.contract;
    if !c.api_routes.is_empty()
        || !c.response_shapes.is_empty()
        || !c.db_schema_notes.is_empty()
        || !c.dom_ids_and_classes.is_empty()
    {
        out.push_str("## Shared Interface Contract (Must Match Exactly)\n");
        if !c.api_routes.is_empty() {
            out.push_str("### API Routes\n");
            for r in &c.api_routes {
                out.push_str(&format!("- {r}\n"));
            }
        }
        if !c.response_shapes.is_empty() {
            out.push_str("### Response Shapes\n");
            for s in &c.response_shapes {
                out.push_str(&format!("- {s}\n"));
            }
        }
        if !c.db_schema_notes.is_empty() {
            out.push_str("### DB / Storage Schema Notes\n");
            for n in &c.db_schema_notes {
                out.push_str(&format!("- {n}\n"));
            }
        }
        if !c.dom_ids_and_classes.is_empty() {
            out.push_str("### DOM IDs & Classes\n");
            for d in &c.dom_ids_and_classes {
                out.push_str(&format!("- {d}\n"));
            }
        }
        out.push('\n');
    }

    if !task.owned_paths.is_empty() {
        out.push_str("## Owned Paths (Strictly Scope All Writes Here)\n");
        for p in &task.owned_paths {
            out.push_str(&format!("- `{p}`\n"));
        }
        out.push_str(
            "Do NOT write or edit files outside `owned_paths`; writes outside this scope will be rejected.\n\n",
        );
    }

    if !task.acceptance_criteria.is_empty() {
        out.push_str("## Acceptance Criteria\n");
        for ac in &task.acceptance_criteria {
            out.push_str(&format!("- [ ] {ac}\n"));
        }
        out.push('\n');
    }

    out.push_str(
        "Implement your assigned slice completely, verify it against the acceptance criteria, and summarize changed files.",
    );
    out
}

/// Parse `swarm_cfg.role_models.get(role)` (`"provider/model"` -> `(Some(provider), Some(model), fallback_chain)`).
pub fn resolve_role_route(
    swarm_cfg: &SwarmConfig,
    role: &str,
) -> (Option<String>, Option<String>, Vec<String>) {
    let role_trim = role.trim();
    let route = swarm_cfg
        .role_models
        .get(role_trim)
        .or_else(|| swarm_cfg.role_models.get(&role_trim.to_ascii_lowercase()));

    let Some(route) = route else {
        return (None, None, Vec::new());
    };

    let (provider, model) = match route.primary.as_deref().map(str::trim) {
        Some(primary) if !primary.is_empty() => {
            if let Some((p, m)) = primary.split_once('/') {
                let p_trim = p.trim();
                let m_trim = m.trim();
                (
                    (!p_trim.is_empty()).then(|| p_trim.to_string()),
                    (!m_trim.is_empty()).then(|| m_trim.to_string()),
                )
            } else {
                (None, Some(primary.to_string()))
            }
        }
        _ => (None, None),
    };

    (provider, model, route.fallback_chain.clone())
}

fn is_code_producer_role(role: &str) -> bool {
    matches!(
        role.trim().to_ascii_lowercase().as_str(),
        "backend" | "frontend" | "coder"
    )
}

fn is_tester_role(role: &str) -> bool {
    role.trim().eq_ignore_ascii_case("tester")
}

fn is_verify_role(role: &str) -> bool {
    matches!(
        role.trim().to_ascii_lowercase().as_str(),
        "verify" | "reviewer"
    )
}

fn normalize_owned_path(p: &str) -> String {
    let s = p.trim().replace('\\', "/");
    s.trim_start_matches("./")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn owned_paths_overlap(a: &[String], b: &[String]) -> bool {
    for pa in a {
        let na = normalize_owned_path(pa);
        if na.is_empty() {
            continue;
        }
        for pb in b {
            let nb = normalize_owned_path(pb);
            if nb.is_empty() {
                continue;
            }
            if na == nb || na.starts_with(&format!("{nb}/")) || nb.starts_with(&format!("{na}/")) {
                return true;
            }
        }
    }
    false
}

/// Automatically enforce role-based wave dependencies (`backend`/`frontend` Wave 1,
/// `tester` Wave 2 unless `tdd_first: true`, `verify`/`reviewer` Wave 3) and serialize
/// code-producing tasks with overlapping `owned_paths`. Validates acyclicity and populates
/// 1-indexed `task.wave`, returning ordered wave task-ID buckets.
pub fn enforce_wave_dependencies(plan: &mut PlanDocument) -> Result<Vec<Vec<String>>> {
    for task in &mut plan.tasks {
        let normalized = crate::swarm::profiles::normalize_role_alias(&task.role);
        if !normalized.is_empty() {
            task.role = normalized.to_ascii_lowercase();
        }
    }
    let code_ids: Vec<String> = plan
        .tasks
        .iter()
        .filter(|t| is_code_producer_role(&t.role))
        .map(|t| t.id.clone())
        .collect();
    let tester_ids: Vec<String> = plan
        .tasks
        .iter()
        .filter(|t| is_tester_role(&t.role))
        .map(|t| t.id.clone())
        .collect();

    // 1. Serialize code-producing tasks that have overlapping owned_paths
    let len = plan.tasks.len();
    for i in 0..len {
        if !is_code_producer_role(&plan.tasks[i].role) {
            continue;
        }
        for j in (i + 1)..len {
            if !is_code_producer_role(&plan.tasks[j].role) {
                continue;
            }
            if owned_paths_overlap(&plan.tasks[i].owned_paths, &plan.tasks[j].owned_paths) {
                let earlier_id = plan.tasks[i].id.clone();
                if !plan.tasks[j].depends_on.contains(&earlier_id) {
                    plan.tasks[j].depends_on.push(earlier_id);
                }
            }
        }
    }

    // 2. Enforce tester -> all code producers (unless tdd_first: true)
    //    and verify/reviewer -> all testers + code producers
    for task in &mut plan.tasks {
        if is_tester_role(&task.role) && !task.tdd_first {
            for cid in &code_ids {
                if cid != &task.id && !task.depends_on.contains(cid) {
                    task.depends_on.push(cid.clone());
                }
            }
        } else if is_verify_role(&task.role) {
            for dep in code_ids.iter().chain(tester_ids.iter()) {
                if dep != &task.id && !task.depends_on.contains(dep) {
                    task.depends_on.push(dep.clone());
                }
            }
        }
    }

    // 3. Validate DAG (uniqueness, missing refs, cycle detection)
    validate_plan_document(plan)?;

    // 4. Compute 1-indexed wave numbers topologically
    let mut wave_by_id: HashMap<String, u32> = HashMap::new();
    let mut remaining: Vec<usize> = (0..plan.tasks.len()).collect();
    let mut guard_iters = 0usize;
    while !remaining.is_empty() && guard_iters <= plan.tasks.len() + 2 {
        guard_iters += 1;
        let mut next_remaining = Vec::new();
        for idx in remaining {
            let deps = &plan.tasks[idx].depends_on;
            if deps.iter().all(|d| wave_by_id.contains_key(d)) {
                let max_dep = deps
                    .iter()
                    .filter_map(|d| wave_by_id.get(d).copied())
                    .max()
                    .unwrap_or(0);
                let w = max_dep + 1;
                plan.tasks[idx].wave = w;
                wave_by_id.insert(plan.tasks[idx].id.clone(), w);
            } else {
                next_remaining.push(idx);
            }
        }
        remaining = next_remaining;
    }

    let max_wave = plan.tasks.iter().map(|t| t.wave).max().unwrap_or(0);
    let mut waves: Vec<Vec<String>> = Vec::with_capacity(max_wave as usize);
    for w in 1..=max_wave {
        let ids: Vec<String> = plan
            .tasks
            .iter()
            .filter(|t| t.wave == w)
            .map(|t| t.id.clone())
            .collect();
        if !ids.is_empty() {
            waves.push(ids);
        }
    }
    Ok(waves)
}

/// Build a rich Wave Gate handoff packet containing modified files, syntax check status,
/// previous wave worker summaries, and the shared contract for downstream waves (e.g. `tester`).
pub fn build_wave_handoff_packet(
    workspace: &std::path::Path,
    plan: &PlanDocument,
    completed_results: &[crate::swarm::SwarmTaskResult],
) -> String {
    let mut ledger = crate::completion_guard::FileMutationLedger::new();
    let mut all_files: Vec<String> = Vec::new();
    let mut worker_notes: Vec<String> = Vec::new();
    for res in completed_results {
        for f in &res.changed_files {
            ledger.record_mutation(f);
            if !all_files.contains(f) {
                all_files.push(f.clone());
            }
        }
        worker_notes.push(format!(
            "- [{} ({})] status={} files=[{}]: {}",
            res.name,
            res.role,
            res.status,
            res.changed_files.join(", "),
            res.summary.chars().take(400).collect::<String>()
        ));
    }
    all_files.sort();

    let syntax_gate =
        crate::completion_guard::evaluate_verification_gate(workspace, &[], &ledger, &[], &[]);
    let syntax_summary = syntax_gate
        .checks
        .iter()
        .find(|c| c.name == "syntax")
        .map(|c| format!("{} ({})", if c.passed { "PASS" } else { "FAIL" }, c.detail))
        .unwrap_or_else(|| "checked".to_string());

    let mut out = String::from("## Previous Wave Handoff Packet\n");
    out.push_str(&format!("Plan Goal: {}\n", plan.goal));
    if !all_files.is_empty() {
        out.push_str(&format!(
            "Modified Files Manifest: {}\n",
            all_files.join(", ")
        ));
    }
    out.push_str(&format!("Quick Syntax Check: {syntax_summary}\n"));
    if !worker_notes.is_empty() {
        out.push_str("Worker Summaries:\n");
        out.push_str(&worker_notes.join("\n"));
        out.push('\n');
    }
    if !plan.contract.api_routes.is_empty() {
        out.push_str(&format!(
            "Contract API Routes: {}\n",
            plan.contract.api_routes.join(", ")
        ));
    }
    if !plan.contract.response_shapes.is_empty() {
        out.push_str(&format!(
            "Contract Response Shapes: {}\n",
            plan.contract.response_shapes.join(" | ")
        ));
    }
    if !plan.contract.dom_ids_and_classes.is_empty() {
        out.push_str(&format!(
            "Contract DOM IDs/Classes: {}\n",
            plan.contract.dom_ids_and_classes.join(", ")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use fero_protocol::{ContractSpec, RoleModelRoute};

    fn sample_plan() -> PlanDocument {
        PlanDocument {
            plan_id: "plan-1".into(),
            goal: "Build a URL shortener".into(),
            complexity: "auto_plan".into(),
            contract: ContractSpec {
                api_routes: vec!["POST /api/shorten".into(), "GET /api/links".into()],
                response_shapes: vec!["{ id, shortUrl, targetUrl }".into()],
                db_schema_notes: vec!["links(id TEXT PRIMARY KEY, target_url TEXT)".into()],
                dom_ids_and_classes: vec!["#shorten-form".into(), ".link-row".into()],
            },
            tasks: vec![
                PlanTaskSpec {
                    id: "t1".into(),
                    title: "Implement backend API".into(),
                    role: "backend".into(),
                    owned_paths: vec!["src/server.js".into(), "src/store.js".into()],
                    depends_on: vec![],
                    acceptance_criteria: vec!["POST /api/shorten returns 201".into()],
                    status: "pending".into(),
                    tdd_first: false,
                    wave: 0,
                },
                PlanTaskSpec {
                    id: "t2".into(),
                    title: "Implement frontend UI".into(),
                    role: "frontend".into(),
                    owned_paths: vec!["public/".into()],
                    depends_on: vec![],
                    acceptance_criteria: vec!["Renders #shorten-form".into()],
                    status: "pending".into(),
                    tdd_first: false,
                    wave: 0,
                },
                PlanTaskSpec {
                    id: "t3".into(),
                    title: "Write E2E tests".into(),
                    role: "tester".into(),
                    owned_paths: vec!["tests/".into()],
                    depends_on: vec!["t1".into(), "t2".into()],
                    acceptance_criteria: vec!["npm test passes".into()],
                    status: "pending".into(),
                    tdd_first: false,
                    wave: 0,
                },
            ],
            verification_commands: vec!["npm test".into()],
            updated_at: "2026-12-25T00:00:00Z".into(),
        }
    }

    #[test]
    fn classify_complexity_distinguishes_direct_and_auto_plan() {
        assert_eq!(
            classify_complexity("What does validate_dag do?"),
            PlanComplexity::Direct
        );
        assert_eq!(
            classify_complexity("fix typo in src/main.rs"),
            PlanComplexity::Direct
        );
        assert_eq!(
            classify_complexity("run cargo test"),
            PlanComplexity::Direct
        );

        assert_eq!(
            classify_complexity("Build an end-to-end URL shortener with frontend and backend"),
            PlanComplexity::AutoPlan
        );
        assert_eq!(
            classify_complexity("/plan migrate auth to JWT"),
            PlanComplexity::AutoPlan
        );
        assert_eq!(
            classify_complexity("Create a plan to add backend API, database schema, and UI"),
            PlanComplexity::AutoPlan
        );
    }

    #[test]
    fn validate_plan_document_accepts_valid_and_rejects_invalid() {
        let valid = sample_plan();
        assert!(validate_plan_document(&valid).is_ok());

        let mut empty_goal = valid.clone();
        empty_goal.goal = "   ".into();
        assert!(validate_plan_document(&empty_goal).is_err());

        let mut empty_tasks = valid.clone();
        empty_tasks.tasks.clear();
        assert!(validate_plan_document(&empty_tasks).is_err());

        let mut dup_id = valid.clone();
        dup_id.tasks[1].id = "t1".into();
        assert!(validate_plan_document(&dup_id).is_err());

        let mut bad_dep = valid.clone();
        bad_dep.tasks[2].depends_on.push("missing".into());
        assert!(validate_plan_document(&bad_dep).is_err());

        let mut cycle = valid.clone();
        cycle.tasks[0].depends_on.push("t3".into());
        assert!(validate_plan_document(&cycle).is_err());

        let mut bad_role = valid;
        bad_role.tasks[0].role = "wizard".into();
        assert!(validate_plan_document(&bad_role).is_err());
    }

    #[test]
    fn plan_to_checklist_and_ready_wave_tasks_work() {
        let mut plan = sample_plan();
        let checklist = plan_to_checklist(&plan);
        assert_eq!(checklist.len(), 3);
        assert_eq!(checklist[0].id, "t1");
        assert_eq!(checklist[0].status, "pending");

        // Initially t1 and t2 are ready (wave of 2).
        let wave1: Vec<&str> = ready_wave_tasks(&plan)
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(wave1, vec!["t1", "t2"]);

        // Complete t1 only -> only t2 is ready (t3 still waits on t2).
        plan.tasks[0].status = "completed".into();
        let wave2: Vec<&str> = ready_wave_tasks(&plan)
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(wave2, vec!["t2"]);

        // Complete t2 -> t3 becomes ready.
        plan.tasks[1].status = "completed".into();
        let wave3: Vec<&str> = ready_wave_tasks(&plan)
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(wave3, vec!["t3"]);
    }

    #[test]
    fn build_worker_contract_prompt_injects_contract_paths_and_criteria() {
        let plan = sample_plan();
        let prompt = build_worker_contract_prompt(&plan, &plan.tasks[0]);
        assert!(prompt.contains("POST /api/shorten"));
        assert!(prompt.contains("{ id, shortUrl, targetUrl }"));
        assert!(prompt.contains("links(id TEXT PRIMARY KEY"));
        assert!(prompt.contains("#shorten-form"));
        assert!(prompt.contains("src/server.js"));
        assert!(prompt.contains("POST /api/shorten returns 201"));
    }

    #[test]
    fn resolve_role_route_parses_provider_model_and_fallbacks() {
        let mut cfg = SwarmConfig::default();
        cfg.role_models.insert(
            "frontend".into(),
            RoleModelRoute {
                primary: Some("anthropic/claude-sonnet-4".into()),
                fallback_chain: vec!["openai/gpt-4o".into()],
            },
        );

        let (prov, mdl, fallbacks) = resolve_role_route(&cfg, "frontend");
        assert_eq!(prov.as_deref(), Some("anthropic"));
        assert_eq!(mdl.as_deref(), Some("claude-sonnet-4"));
        assert_eq!(fallbacks, vec!["openai/gpt-4o".to_string()]);

        let (p2, m2, f2) = resolve_role_route(&cfg, "backend");
        assert_eq!(p2, None);
        assert_eq!(m2, None);
        assert!(f2.is_empty());
    }
}
