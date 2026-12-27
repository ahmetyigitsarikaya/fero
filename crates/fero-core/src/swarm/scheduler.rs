//! Wave-gated plan scheduling and parallel DAG batch orchestration for `SwarmCoordinator`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock as StdRwLock};

use fero_protocol::{DaemonEvent, PlanDocument};
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::dag::{collect_transitive_dependents, validate_dag, DagNodeSpec};
use super::guard::SwarmTokenBudget;
use super::mailbox::SwarmMailbox;
use super::{SwarmCoordinator, SwarmTaskResult, SwarmTaskSpec};
use crate::error::{CoreError, Result};

impl SwarmCoordinator {
    pub async fn spawn_plan_wave(
        &self,
        parent_session_id: Uuid,
        plan: &PlanDocument,
        auto_merge: bool,
        cancel_token: CancellationToken,
    ) -> Result<Vec<SwarmTaskResult>> {
        crate::swarm::plan_bridge::validate_plan_document(plan)?;
        let ready = crate::swarm::plan_bridge::ready_wave_tasks(plan);
        if ready.is_empty() {
            return Ok(Vec::new());
        }
        let tasks: Vec<SwarmTaskSpec> = ready
            .into_iter()
            .map(|task| SwarmTaskSpec {
                name: task.id.clone(),
                agent_id: None,
                prompt: crate::swarm::plan_bridge::build_worker_contract_prompt(plan, task),
                isolate_worktree: false,
                skill: None,
                role: Some(task.role.clone()),
                isolation: None,
                provider: None,
                model: None,
                think_level: None,
                depends_on: Vec::new(),
                share_worktree_of: None,
                blackboard_keys: Vec::new(),
                preload_skills: Vec::new(),
                owned_paths: task.owned_paths.clone(),
                wave_index: task.wave,
                extra_capabilities: Vec::new(),
                wall_timeout_secs: 0,
                require_finish_subtask: true,
                thinking_mode: None,
                context_profile: None,
                context_limit_tokens: None,
                max_steps: None,
            })
            .collect();
        self.spawn_batch(parent_session_id, tasks, auto_merge, cancel_token)
            .await
    }

    /// Execute a structured `PlanDocument` across gated waves (Wave 1 -> Handoff -> Wave 2 -> Wave 3),
    /// enforcing role dependencies (`backend`/`frontend` Wave 1, `tester` Wave 2, `verify` Wave 3)
    /// and injecting the previous wave's Handoff Packet into downstream waves.
    pub async fn spawn_plan_waves_gated(
        &self,
        parent_session_id: Uuid,
        plan: &mut PlanDocument,
        auto_merge: bool,
        cancel_token: CancellationToken,
    ) -> Result<Vec<SwarmTaskResult>> {
        let waves = crate::swarm::plan_bridge::enforce_wave_dependencies(plan)?;
        let run_id = format!(
            "waves-{}",
            Uuid::new_v4()
                .simple()
                .to_string()
                .chars()
                .take(8)
                .collect::<String>()
        );
        let mut all_results: Vec<SwarmTaskResult> = Vec::new();
        let mut handoff_packet = String::new();
        let mut upstream_failed = false;

        for (idx, wave_ids) in waves.into_iter().enumerate() {
            let wave_index = (idx + 1) as u32;
            let wave_started_ms = crate::swarm::timer::now_epoch_ms();
            let wave_instant = std::time::Instant::now();

            if upstream_failed || cancel_token.is_cancelled() {
                let _ = self
                    .bus
                    .emit(
                        Some(parent_session_id),
                        DaemonEvent::WaveStateChanged {
                            session_id: parent_session_id,
                            run_id: run_id.clone(),
                            wave: fero_protocol::WaveState {
                                wave_index,
                                status: "skipped".into(),
                                task_ids: wave_ids.clone(),
                                started_at_ms: wave_started_ms,
                                ended_at_ms: Some(crate::swarm::timer::now_epoch_ms()),
                                duration_ms: Some(0),
                                handoff_summary: Some(
                                    "Skipped because an upstream wave failed or was cancelled."
                                        .into(),
                                ),
                            },
                        },
                    )
                    .await;
                continue;
            }

            let _ = self
                .bus
                .emit(
                    Some(parent_session_id),
                    DaemonEvent::WaveStateChanged {
                        session_id: parent_session_id,
                        run_id: run_id.clone(),
                        wave: fero_protocol::WaveState {
                            wave_index,
                            status: "running".into(),
                            task_ids: wave_ids.clone(),
                            started_at_ms: wave_started_ms,
                            ended_at_ms: None,
                            duration_ms: None,
                            handoff_summary: None,
                        },
                    },
                )
                .await;

            let wave_specs: Vec<SwarmTaskSpec> = plan
                .tasks
                .iter()
                .filter(|t| wave_ids.contains(&t.id))
                .map(|task| {
                    let mut prompt =
                        crate::swarm::plan_bridge::build_worker_contract_prompt(plan, task);
                    if !handoff_packet.is_empty() {
                        prompt.push_str("\n\n");
                        prompt.push_str(&handoff_packet);
                    }
                    SwarmTaskSpec {
                        name: task.id.clone(),
                        agent_id: None,
                        prompt,
                        isolate_worktree: false,
                        skill: None,
                        role: Some(task.role.clone()),
                        isolation: None,
                        provider: None,
                        model: None,
                        think_level: None,
                        depends_on: Vec::new(),
                        share_worktree_of: None,
                        blackboard_keys: Vec::new(),
                        preload_skills: Vec::new(),
                        owned_paths: task.owned_paths.clone(),
                        wave_index,
                        extra_capabilities: Vec::new(),
                        wall_timeout_secs: 0,
                        require_finish_subtask: true,
                        thinking_mode: None,
                        context_profile: None,
                        context_limit_tokens: None,
                        max_steps: None,
                    }
                })
                .collect();

            let wave_results = self
                .spawn_batch(
                    parent_session_id,
                    wave_specs,
                    auto_merge,
                    cancel_token.clone(),
                )
                .await?;
            let wave_ok = wave_results.iter().all(|r| r.ok);
            if !wave_ok {
                upstream_failed = true;
            }
            handoff_packet = crate::swarm::plan_bridge::build_wave_handoff_packet(
                Path::new(&self.config.project.root),
                plan,
                &wave_results,
            );
            let wave_ended_ms = crate::swarm::timer::now_epoch_ms();
            let wave_dur_ms = wave_instant.elapsed().as_millis() as u64;
            let _ = self
                .bus
                .emit(
                    Some(parent_session_id),
                    DaemonEvent::WaveStateChanged {
                        session_id: parent_session_id,
                        run_id: run_id.clone(),
                        wave: fero_protocol::WaveState {
                            wave_index,
                            status: if wave_ok { "completed" } else { "failed" }.into(),
                            task_ids: wave_ids,
                            started_at_ms: wave_started_ms,
                            ended_at_ms: Some(wave_ended_ms),
                            duration_ms: Some(wave_dur_ms),
                            handoff_summary: Some(
                                handoff_packet.chars().take(500).collect::<String>(),
                            ),
                        },
                    },
                )
                .await;

            all_results.extend(wave_results);
        }

        Ok(all_results)
    }

    /// Spawn a single on-demand sub-agent (`spawn_subagent` tool) and return its structured report.
    #[allow(clippy::too_many_arguments)]
    pub async fn spawn_single_on_demand(
        &self,
        parent_session_id: Uuid,
        role: String,
        task: String,
        owned_paths: Vec<String>,
        extra_capabilities: Vec<fero_protocol::CapabilityTag>,
        timeout_secs: Option<u64>,
        cancel_token: CancellationToken,
    ) -> Result<SwarmTaskResult> {
        self.spawn_single_on_demand_with_options(
            parent_session_id,
            role,
            task,
            owned_paths,
            extra_capabilities,
            timeout_secs,
            None,
            None,
            None,
            None,
            cancel_token,
        )
        .await
    }

    /// Spawn a single on-demand sub-agent with explicit `ThinkingMode` and `ContextProfile` overrides.
    #[allow(clippy::too_many_arguments)]
    pub async fn spawn_single_on_demand_with_options(
        &self,
        parent_session_id: Uuid,
        role: String,
        task: String,
        owned_paths: Vec<String>,
        extra_capabilities: Vec<fero_protocol::CapabilityTag>,
        timeout_secs: Option<u64>,
        thinking_mode: Option<fero_protocol::ThinkingMode>,
        context_profile: Option<fero_protocol::ContextProfile>,
        context_limit_tokens: Option<u32>,
        max_steps: Option<u32>,
        cancel_token: CancellationToken,
    ) -> Result<SwarmTaskResult> {
        let spec = SwarmTaskSpec {
            name: format!(
                "{}-{}",
                role,
                Uuid::new_v4()
                    .simple()
                    .to_string()
                    .chars()
                    .take(6)
                    .collect::<String>()
            ),
            agent_id: None,
            prompt: task,
            isolate_worktree: false,
            skill: None,
            role: Some(role),
            isolation: None,
            provider: None,
            model: None,
            think_level: None,
            depends_on: Vec::new(),
            share_worktree_of: None,
            blackboard_keys: Vec::new(),
            preload_skills: Vec::new(),
            owned_paths,
            wave_index: 1,
            extra_capabilities,
            wall_timeout_secs: timeout_secs.unwrap_or(0),
            require_finish_subtask: true,
            thinking_mode,
            context_profile,
            context_limit_tokens,
            max_steps,
        };
        let mut res = self
            .spawn_batch(
                parent_session_id,
                vec![spec],
                self.swarm_config.get().auto_merge_verified,
                cancel_token,
            )
            .await?;
        res.pop()
            .ok_or_else(|| CoreError::Config("on-demand subagent produced no result".into()))
    }

    /// Spawn a DAG batch of subagents with strict validation, opt-in routing,
    /// shared worktree serialization, and instant transitive failure cascade.
    pub fn spawn_batch(
        &self,
        parent_session_id: Uuid,
        tasks: Vec<SwarmTaskSpec>,
        auto_merge: bool,
        cancel_token: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Vec<SwarmTaskResult>>> + Send + '_>,
    > {
        self.spawn_batch_at_depth(parent_session_id, tasks, auto_merge, 1, cancel_token)
    }

    pub fn spawn_batch_at_depth(
        &self,
        parent_session_id: Uuid,
        mut tasks: Vec<SwarmTaskSpec>,
        auto_merge: bool,
        depth: u32,
        cancel_token: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Vec<SwarmTaskResult>>> + Send + '_>,
    > {
        Box::pin(async move {
            if tasks.is_empty() {
                return Ok(Vec::new());
            }

            let is_interaction_app = self
                .storage
                .get_session_kind(parent_session_id)
                .await
                .unwrap_or_default()
                == fero_protocol::SessionKind::InteractionApp;
            if is_interaction_app {
                if let Some(ref im) = self.interaction_manager {
                    im.set_enabled(true).await;
                    if im.config().default_mode == fero_protocol::InteractionMode::Off {
                        im.set_mode(fero_protocol::InteractionMode::Guide).await;
                    }
                }
                for task in &mut tasks {
                    if !task
                        .extra_capabilities
                        .contains(&fero_protocol::CapabilityTag::DesktopInteraction)
                    {
                        task.extra_capabilities
                            .push(fero_protocol::CapabilityTag::DesktopInteraction);
                    }
                }
            }

            let swarm_cfg = self.swarm_config.get();
            if !swarm_cfg.enabled {
                return Err(CoreError::Config("swarm execution is disabled".into()));
            }
            if depth > swarm_cfg.max_depth {
                return Err(CoreError::InvalidParams(format!(
                    "swarm max_depth ({}) exceeded at depth {depth}",
                    swarm_cfg.max_depth
                )));
            }

            // 0. Normalize optional `name` and `agent_id` so LLMs can omit either cleanly.
            let mut tasks = tasks;
            let mut used_names = std::collections::HashSet::new();
            for (idx, t) in tasks.iter_mut().enumerate() {
                if t.name.trim().is_empty() {
                    let base = t
                        .agent_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .or_else(|| t.role.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                        .unwrap_or("worker");
                    let mut candidate = base.to_string();
                    if !used_names.insert(candidate.clone()) {
                        candidate = format!("{base}-{}", idx + 1);
                        used_names.insert(candidate.clone());
                    }
                    t.name = candidate;
                } else {
                    used_names.insert(t.name.clone());
                }
            }

            // 1. Validate DAG structure before creating any worktree or spending tokens
            let dag_nodes: Vec<DagNodeSpec> = tasks
                .iter()
                .map(|t| DagNodeSpec {
                    id: t.name.clone(),
                    depends_on: t.depends_on.clone(),
                    share_worktree_of: t.share_worktree_of.clone(),
                })
                .collect();
            let validated = validate_dag(&dag_nodes)?;

            let run_id = format!(
                "run-{}",
                Uuid::new_v4()
                    .simple()
                    .to_string()
                    .chars()
                    .take(8)
                    .collect::<String>()
            );
            let max_parallel = swarm_cfg.max_parallel_agents.max(1) as usize;
            let semaphore = Arc::new(Semaphore::new(max_parallel));
            let swarm_budget = SwarmTokenBudget::new(swarm_cfg.max_swarm_tokens);
            let mailbox = SwarmMailbox::new();

            // Shared DAG completion state & per-worktree write semaphores
            let task_outcomes: Arc<StdRwLock<HashMap<String, String>>> =
                Arc::new(StdRwLock::new(HashMap::new()));
            let worktree_paths: Arc<StdRwLock<HashMap<String, (String, PathBuf)>>> =
                Arc::new(StdRwLock::new(HashMap::new()));
            let worktree_locks: Arc<StdRwLock<HashMap<String, Arc<Semaphore>>>> =
                Arc::new(StdRwLock::new(HashMap::new()));
            let notify = Arc::new(Notify::new());

            let specs_by_name: HashMap<String, SwarmTaskSpec> =
                tasks.into_iter().map(|t| (t.name.clone(), t)).collect();

            let mut join_set = JoinSet::new();
            for (idx, task_name) in validated.order.iter().enumerate() {
                let Some(spec) = specs_by_name.get(task_name).cloned() else {
                    continue;
                };
                let short_id: String = Uuid::new_v4()
                    .simple()
                    .to_string()
                    .chars()
                    .take(8)
                    .collect();
                let task_id = format!("t{idx}-{short_id}");
                let agent_id = format!("subagent-{short_id}");
                let deps = validated
                    .effective_deps
                    .get(task_name)
                    .cloned()
                    .unwrap_or_default();
                let validated_clone = validated.clone();

                let coord = self.clone();
                let sem = semaphore.clone();
                let budget = swarm_budget.clone();
                let mb = mailbox.clone();
                let outcomes = task_outcomes.clone();
                let wt_map = worktree_paths.clone();
                let wt_locks = worktree_locks.clone();
                let notif = notify.clone();
                let parent_cancel = cancel_token.clone();
                let run_id_cl = run_id.clone();
                let cfg_snapshot = swarm_cfg.clone();

                join_set.spawn(async move {
                    // Wait for upstream DAG dependencies or immediate failure cascade
                    loop {
                        if parent_cancel.is_cancelled() {
                            if let Ok(mut g) = outcomes.write() {
                                g.insert(spec.name.clone(), "cancelled".into());
                            }
                            notif.notify_waiters();
                            return coord
                                .emit_skipped_or_cancelled(
                                    parent_session_id,
                                    &run_id_cl,
                                    task_id,
                                    agent_id,
                                    &spec,
                                    "cancelled",
                                    "cancelled before start",
                                )
                                .await;
                        }

                        let mut failed_upstream: Option<(String, String)> = None;
                        let mut all_ready = true;
                        if let Ok(g) = outcomes.read() {
                            for dep in &deps {
                                match g.get(dep) {
                                    Some(st) if st == "completed" => {}
                                    Some(st) => {
                                        failed_upstream = Some((dep.clone(), st.clone()));
                                        break;
                                    }
                                    None => {
                                        all_ready = false;
                                    }
                                }
                            }
                        }

                        if let Some((dep, dep_st)) = failed_upstream {
                            let reason =
                                format!("Upstream task '{dep}' did not complete (status={dep_st})");
                            if let Ok(mut g) = outcomes.write() {
                                g.insert(spec.name.clone(), "skipped".into());
                                for down in
                                    collect_transitive_dependents(&validated_clone, &spec.name)
                                {
                                    g.entry(down).or_insert_with(|| "skipped".into());
                                }
                            }
                            notif.notify_waiters();
                            return coord
                                .emit_skipped_or_cancelled(
                                    parent_session_id,
                                    &run_id_cl,
                                    task_id,
                                    agent_id,
                                    &spec,
                                    "skipped",
                                    &reason,
                                )
                                .await;
                        }

                        if all_ready {
                            break;
                        }
                        tokio::select! {
                            _ = parent_cancel.cancelled() => continue,
                            _ = notif.notified() => {}
                        }
                    }

                    // If sharing a worktree, serialize write access via per-worktree semaphore
                    let shared_wt_permit = if let Some(ref owner_name) = spec.share_worktree_of {
                        let wt_sem = wt_locks.write().ok().map(|mut g| {
                            g.entry(owner_name.clone())
                                .or_insert_with(|| Arc::new(Semaphore::new(1)))
                                .clone()
                        });
                        match wt_sem {
                            Some(s) => s.acquire_owned().await.ok(),
                            None => None,
                        }
                    } else {
                        None
                    };

                    let _global_permit = sem.acquire_owned().await.ok();
                    let shared_target = spec
                        .share_worktree_of
                        .as_ref()
                        .and_then(|owner| wt_map.read().ok().and_then(|g| g.get(owner).cloned()));

                    let res = coord
                        .execute_one_task(
                            parent_session_id,
                            run_id_cl,
                            task_id,
                            agent_id,
                            spec.clone(),
                            cfg_snapshot,
                            depth,
                            auto_merge,
                            budget,
                            mb,
                            shared_target,
                            &wt_map,
                            parent_cancel,
                        )
                        .await;

                    if let Ok(mut g) = outcomes.write() {
                        g.insert(spec.name.clone(), res.status.clone());
                    }
                    drop(shared_wt_permit);
                    notif.notify_waiters();
                    res
                });
            }

            let mut results = Vec::new();
            while let Some(joined) = join_set.join_next().await {
                if let Ok(res) = joined {
                    results.push(res);
                }
            }
            Ok(results)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn emit_skipped_or_cancelled(
        &self,
        session_id: Uuid,
        run_id: &str,
        task_id: String,
        agent_id: String,
        spec: &SwarmTaskSpec,
        status: &str,
        reason: &str,
    ) -> SwarmTaskResult {
        let role = spec.role.clone().unwrap_or_else(|| "coder".into());
        let primary_p = self.llm_router.active_provider_name().await;
        let primary_m = self.llm_router.active_model_name().await;
        let _ = self
            .bus
            .emit(
                Some(session_id),
                DaemonEvent::SubagentCompleted {
                    run_id: run_id.to_string(),
                    agent_id: agent_id.clone(),
                    role: role.clone(),
                    status: status.to_string(),
                    summary: reason.to_string(),
                    tokens_used: 0,
                    duration_ms: 0,
                    changed_files: vec![],
                    worktree_id: None,
                    error: Some(reason.to_string()),
                },
            )
            .await;
        SwarmTaskResult {
            task_id,
            name: spec.name.clone(),
            agent_id,
            role,
            status: status.to_string(),
            provider: primary_p,
            model: primary_m,
            ok: false,
            summary: reason.to_string(),
            tokens_used: 0,
            duration_ms: 0,
            changed_files: vec![],
            effective_isolation: "none".into(),
            isolation_fallback_reason: None,
            worktree_branch: None,
            merge_outcome: None,
            failover_history: vec![],
            failure_kind: Some(status.to_string()),
            error: Some(reason.to_string()),
        }
    }
}
