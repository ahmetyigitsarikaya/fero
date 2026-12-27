//! Single-task execution, model routing, worktree setup, reassignment, and resume.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock as StdRwLock};

use chrono::Utc;
use fero_protocol::{ActionKind, DaemonEvent, PermissionDecision, SwarmConfig, ThinkLevel};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::guard::SwarmTokenBudget;
use super::mailbox::SwarmMailbox;
use super::profiles::{resolve_profile, IsolationMode};
use super::runner::{
    run_subagent_loop, FailoverEvent, SteerQueue, SubagentExecutionReport, SubagentLaunchParams,
    SubagentRunContext,
};
use super::{ActiveHandle, SwarmCoordinator, SwarmStatusEntry, SwarmTaskResult, SwarmTaskSpec};
use crate::error::{CoreError, Result};
use crate::llm::LlmMessage;
use crate::worktree::{MergeOutcome, MergeStrategy, WorktreeManager};

impl SwarmCoordinator {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn execute_one_task(
        &self,
        session_id: Uuid,
        run_id: String,
        task_id: String,
        agent_id: String,
        spec: SwarmTaskSpec,
        swarm_cfg: SwarmConfig,
        depth: u32,
        auto_merge: bool,
        swarm_budget: SwarmTokenBudget,
        mailbox: SwarmMailbox,
        shared_worktree: Option<(String, PathBuf)>,
        wt_map: &Arc<StdRwLock<HashMap<String, (String, PathBuf)>>>,
        parent_cancel: CancellationToken,
    ) -> SwarmTaskResult {
        let profile = resolve_profile(Path::new(&self.config.project.root), spec.role.as_deref());
        let primary_p = self.llm_router.active_provider_name().await;
        let primary_m = self.llm_router.active_model_name().await;
        let options = self.llm_router.list_enabled_model_entries().await;

        let (role_provider, role_model, role_fallbacks) = if swarm_cfg.multi_provider_routing {
            let role_key = spec.role.as_deref().unwrap_or(&profile.name);
            let parsed = crate::swarm::plan_bridge::resolve_role_route(&swarm_cfg, role_key);
            if parsed.0.is_none() && parsed.1.is_none() && parsed.2.is_empty() {
                crate::swarm::plan_bridge::resolve_role_route(&swarm_cfg, &profile.name)
            } else {
                parsed
            }
        } else {
            (None, None, Vec::new())
        };

        let req_provider = spec
            .provider
            .as_deref()
            .or(role_provider.as_deref())
            .or(profile.preferred_provider.as_deref());
        let req_model = spec
            .model
            .as_deref()
            .or(role_model.as_deref())
            .or(profile.preferred_model.as_deref());
        let mut fallback_specs = role_fallbacks;
        fallback_specs.extend(profile.fallback_models.iter().cloned());
        let route = self
            .model_pool
            .resolve_route(crate::swarm::model_pool::RouteRequest {
                swarm_cfg: &swarm_cfg,
                options: &options,
                primary_provider: &primary_p,
                primary_model: &primary_m,
                requested_provider: req_provider,
                requested_model: req_model,
                fallback_specs: &fallback_specs,
            });
        if let Some(ref notice) = route.clamped_notice {
            let _ = self
                .bus
                .emit(
                    Some(session_id),
                    DaemonEvent::LogEntry {
                        level: "warn".into(),
                        message: notice.clone(),
                    },
                )
                .await;
        }

        // Resolve isolation mode (worktree falls back cleanly to file_lease if non-Git or unborn HEAD)
        let requested_iso = spec
            .isolation
            .as_deref()
            .and_then(IsolationMode::parse)
            .unwrap_or_else(|| {
                if spec.share_worktree_of.is_some() {
                    IsolationMode::SharedWorktree
                } else if spec.isolate_worktree {
                    IsolationMode::Worktree
                } else if spec.role.is_some() {
                    profile.isolation
                } else {
                    IsolationMode::FileLease
                }
            });

        let mut created_own_worktree = false;
        let mut isolation_fallback_reason: Option<String> = None;
        let (effective_iso, workspace_dir, worktree_id, worktree_branch) = match requested_iso {
            IsolationMode::Readonly => (
                IsolationMode::Readonly,
                PathBuf::from(&self.config.project.root),
                None,
                None,
            ),
            IsolationMode::SharedWorktree => {
                if let Some((wt_id, wt_path)) = shared_worktree {
                    let br = WorktreeManager::branch_name(&wt_id);
                    (
                        IsolationMode::SharedWorktree,
                        wt_path,
                        Some(wt_id),
                        Some(br),
                    )
                } else {
                    isolation_fallback_reason =
                        Some("shared worktree unavailable; fell back to file_lease".into());
                    (
                        IsolationMode::FileLease,
                        PathBuf::from(&self.config.project.root),
                        None,
                        None,
                    )
                }
            }
            IsolationMode::Worktree => match self.worktree_manager.create(&task_id, None).await {
                Ok(info) => {
                    created_own_worktree = true;
                    let path = PathBuf::from(&info.path);
                    if let Ok(mut g) = wt_map.write() {
                        g.insert(spec.name.clone(), (task_id.clone(), path.clone()));
                    }
                    (
                        IsolationMode::Worktree,
                        path,
                        Some(task_id.clone()),
                        Some(info.branch),
                    )
                }
                Err(err) => {
                    let reason = format!("worktree unavailable ({err}); fell back to file_lease");
                    tracing::info!(
                        task = %spec.name,
                        reason = %err,
                        "worktree unavailable (non-Git or unborn HEAD); falling back to file_lease isolation"
                    );
                    isolation_fallback_reason = Some(reason);
                    (
                        IsolationMode::FileLease,
                        PathBuf::from(&self.config.project.root),
                        None,
                        None,
                    )
                }
            },
            IsolationMode::FileLease => (
                IsolationMode::FileLease,
                PathBuf::from(&self.config.project.root),
                None,
                None,
            ),
        };

        // Register child cancel token & steer queue
        let child_cancel = parent_cancel.child_token();
        let steer_queue = SteerQueue::default();
        if let Ok(mut g) = self.active_handles.write() {
            g.insert(
                agent_id.clone(),
                ActiveHandle {
                    cancel: child_cancel.clone(),
                    steer: steer_queue.clone(),
                },
            );
        }
        if let Ok(mut g) = self.active_tasks.write() {
            g.insert(
                task_id.clone(),
                SwarmStatusEntry {
                    task_id: task_id.clone(),
                    name: spec.name.clone(),
                    agent_id: agent_id.clone(),
                    role: profile.name.clone(),
                    provider: route.provider.clone(),
                    model: route.model.clone(),
                    state: "running".into(),
                    isolate_worktree: worktree_id.is_some(),
                    tokens_used: 0,
                },
            );
        }

        let think_level = spec
            .think_level
            .as_deref()
            .and_then(ThinkLevel::parse)
            .unwrap_or(profile.think_level);

        let mut extra_skills = spec.preload_skills.clone();
        if let Some(ref sk) = spec.skill {
            extra_skills.push(sk.clone());
        }

        let report: SubagentExecutionReport = run_subagent_loop(
            SubagentRunContext {
                config: self.config.clone(),
                swarm_cfg: swarm_cfg.clone(),
                storage: self.storage.clone(),
                bus: self.bus.clone(),
                permission_gate: self.permission_gate.clone(),
                secret_vault: self.secret_vault.clone(),
                sandbox: self.sandbox.clone(),
                llm_router: self.llm_router.clone(),
                registry: self.registry.clone(),
                blackboard: self.blackboard.clone(),
                ast_indexer: self.ast_indexer.clone(),
                mcp_manager: self.mcp_manager.clone(),
                browser_manager: self.browser_manager.clone(),
                interaction_manager: self.interaction_manager.clone(),
                pending_inputs: self.pending_inputs.clone(),
                model_pool: self.model_pool.clone(),
                file_leases: self.file_leases.clone(),
                mailbox,
                swarm_budget,
                steer_queue,
                cancel_token: child_cancel,
            },
            SubagentLaunchParams {
                run_id,
                session_id,
                agent_id: agent_id.clone(),
                task_name: spec.name.clone(),
                prompt: spec.prompt,
                profile: profile.clone(),
                provider: route.provider,
                model: route.model,
                think_level,
                isolation: effective_iso,
                workspace_dir,
                worktree_id: worktree_id.clone(),
                depth,
                blackboard_keys: spec.blackboard_keys,
                extra_skills,
                owned_paths: spec.owned_paths,
                initial_messages: None,
                prior_failovers: vec![],
                wave_index: spec.wave_index,
                extra_capabilities: spec.extra_capabilities,
                wall_timeout_secs: spec.wall_timeout_secs,
                handoff_context: None,
                require_finish_subtask: spec.require_finish_subtask,
                thinking_mode: spec.thinking_mode,
                context_profile: spec.context_profile,
                context_limit_tokens: spec.context_limit_tokens,
                max_steps: spec.max_steps,
                inherit_full_capabilities: self.config.swarm.defaults.inherit_full_capabilities,
            },
        )
        .await;

        if let Ok(mut g) = self.active_handles.write() {
            g.remove(&agent_id);
        }
        if let Ok(mut g) = self.active_tasks.write() {
            if let Some(e) = g.get_mut(&task_id) {
                e.state = report.status.clone();
                e.provider = report.provider.clone();
                e.model = report.model.clone();
                e.tokens_used = report.tokens_used;
            }
        }

        // Publish summary to session blackboard
        let _ = self
            .blackboard
            .set(
                session_id,
                &agent_id,
                &format!("swarm.result.{}", spec.name),
                &serde_json::json!({
                    "task_id": task_id,
                    "agent_id": agent_id,
                    "role": report.role,
                    "status": report.status,
                    "summary": report.summary,
                    "changed_files": report.changed_files,
                    "worktree_branch": worktree_branch,
                }),
            )
            .await;

        // Auto-merge if requested & permitted
        let mut merge_outcome = None;
        if created_own_worktree
            && report.status == "completed"
            && (auto_merge || swarm_cfg.auto_merge_verified)
        {
            if let Some(ref wt_id) = worktree_id {
                let can_merge = matches!(
                    self.permission_gate
                        .evaluate(ActionKind::WriteFileWorkspace, &self.config.project.root)
                        .await,
                    Ok(PermissionDecision::Allow)
                );
                if can_merge {
                    match self
                        .worktree_manager
                        .merge_back(wt_id, MergeStrategy::Merge)
                        .await
                    {
                        Ok(outcome) => {
                            let merged = outcome.merged;
                            merge_outcome = Some(outcome);
                            if merged {
                                let _ = self.worktree_manager.cleanup(wt_id).await;
                            }
                        }
                        Err(e) => {
                            merge_outcome = Some(MergeOutcome {
                                task_id: wt_id.clone(),
                                branch: worktree_branch.clone().unwrap_or_default(),
                                merged: false,
                                conflicts: vec![],
                                message: e.to_string(),
                            });
                        }
                    }
                }
            }
        }

        SwarmTaskResult {
            task_id,
            name: spec.name,
            agent_id,
            role: report.role,
            ok: report.status == "completed",
            status: report.status,
            provider: report.provider,
            model: report.model,
            summary: report.summary,
            tokens_used: report.tokens_used,
            duration_ms: report.duration_ms,
            changed_files: report.changed_files,
            effective_isolation: effective_iso.as_str().to_string(),
            isolation_fallback_reason,
            worktree_branch,
            merge_outcome,
            failover_history: report.failover_history,
            failure_kind: report.failure_kind,
            error: report.error,
        }
    }

    /// Tier-2 Orchestrator/Operator Reassignment: loads preserved checkpoint & worktree,
    /// enforces opt-in routing policy, injects handoff note, and finishes the task.
    pub async fn reassign_subagent(
        &self,
        agent_id: &str,
        provider: &str,
        model: &str,
        think_level: Option<ThinkLevel>,
        instruction: Option<String>,
        cancel_token: CancellationToken,
    ) -> Result<SubagentExecutionReport> {
        let swarm_cfg = self.swarm_config.get();
        let primary_p = self.llm_router.active_provider_name().await;
        if !swarm_cfg.multi_provider_routing && !provider.eq_ignore_ascii_case(&primary_p) {
            return Err(CoreError::PermissionDenied(
                "multi_provider_routing is OFF; enable it via `swarm.config.set` before reassigning to another provider".into(),
            ));
        }

        let row = self
            .storage
            .get_subagent_run(agent_id)
            .await?
            .ok_or_else(|| CoreError::CapabilityNotFound(format!("subagent '{agent_id}'")))?;

        let mut msgs: Vec<LlmMessage> =
            serde_json::from_str(&row.messages_checkpoint_json).unwrap_or_default();
        let handoff = format!(
            "Taking over from {}/{} which stopped with status '{}' ({}). Existing files are preserved.{}",
            row.provider,
            row.model,
            row.status,
            row.error.as_deref().unwrap_or("unknown"),
            instruction
                .as_deref()
                .map(|i| format!(" Additional operator instruction: {i}"))
                .unwrap_or_default()
        );
        msgs.push(LlmMessage {
            role: "user".into(),
            content: Some(handoff),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![],
        });

        let mut failovers: Vec<FailoverEvent> =
            serde_json::from_str(&row.failover_history_json).unwrap_or_default();
        failovers.push(FailoverEvent {
            timestamp: Utc::now().to_rfc3339(),
            from_provider: row.provider.clone(),
            from_model: row.model.clone(),
            to_provider: provider.to_string(),
            to_model: model.to_string(),
            reason: row
                .error
                .clone()
                .unwrap_or_else(|| "manual reassignment".into()),
            tier: 2,
        });

        let session_id = Uuid::parse_str(&row.session_id).unwrap_or_else(|_| Uuid::new_v4());
        let _ = self
            .bus
            .emit(
                Some(session_id),
                DaemonEvent::SubagentFailover {
                    run_id: row.run_id.clone(),
                    agent_id: row.agent_id.clone(),
                    from_provider: row.provider.clone(),
                    from_model: row.model.clone(),
                    to_provider: provider.to_string(),
                    to_model: model.to_string(),
                    reason: row.error.clone().unwrap_or_else(|| "reassigned".into()),
                    tier: 2,
                },
            )
            .await;

        let profile = resolve_profile(Path::new(&self.config.project.root), Some(&row.role));
        let workspace_dir = row
            .worktree_path
            .as_deref()
            .filter(|p| Path::new(p).is_dir())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&self.config.project.root));
        let isolation = IsolationMode::parse(&row.isolation).unwrap_or(IsolationMode::FileLease);

        let report = run_subagent_loop(
            SubagentRunContext {
                config: self.config.clone(),
                swarm_cfg: swarm_cfg.clone(),
                storage: self.storage.clone(),
                bus: self.bus.clone(),
                permission_gate: self.permission_gate.clone(),
                secret_vault: self.secret_vault.clone(),
                sandbox: self.sandbox.clone(),
                llm_router: self.llm_router.clone(),
                registry: self.registry.clone(),
                blackboard: self.blackboard.clone(),
                ast_indexer: self.ast_indexer.clone(),
                mcp_manager: self.mcp_manager.clone(),
                browser_manager: self.browser_manager.clone(),
                interaction_manager: self.interaction_manager.clone(),
                pending_inputs: self.pending_inputs.clone(),
                model_pool: self.model_pool.clone(),
                file_leases: self.file_leases.clone(),
                mailbox: SwarmMailbox::new(),
                swarm_budget: SwarmTokenBudget::new(swarm_cfg.max_swarm_tokens),
                steer_queue: SteerQueue::default(),
                cancel_token,
            },
            SubagentLaunchParams {
                run_id: row.run_id,
                session_id,
                agent_id: row.agent_id,
                task_name: row.task_name,
                prompt: String::new(),
                profile: profile.clone(),
                provider: provider.to_string(),
                model: model.to_string(),
                think_level: think_level.unwrap_or(profile.think_level),
                isolation,
                workspace_dir,
                worktree_id: row.worktree_id,
                depth: row.depth,
                blackboard_keys: vec![],
                extra_skills: vec![],
                owned_paths: vec![],
                initial_messages: Some(msgs),
                prior_failovers: failovers,
                wave_index: 0,
                extra_capabilities: vec![],
                wall_timeout_secs: 0,
                handoff_context: None,
                require_finish_subtask: false,
                thinking_mode: None,
                context_profile: None,
                context_limit_tokens: None,
                max_steps: None,
                inherit_full_capabilities: self.config.swarm.defaults.inherit_full_capabilities,
            },
        )
        .await;
        Ok(report)
    }

    /// Wake a completed or interrupted subagent with its saved checkpoint & worktree intact.
    pub async fn resume_subagent(
        &self,
        agent_id: &str,
        prompt: &str,
        cancel_token: CancellationToken,
    ) -> Result<SubagentExecutionReport> {
        let row = self
            .storage
            .get_subagent_run(agent_id)
            .await?
            .ok_or_else(|| CoreError::CapabilityNotFound(format!("subagent '{agent_id}'")))?;
        let mut msgs: Vec<LlmMessage> =
            serde_json::from_str(&row.messages_checkpoint_json).unwrap_or_default();
        msgs.push(LlmMessage {
            role: "user".into(),
            content: Some(prompt.to_string()),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![],
        });
        let swarm_cfg = self.swarm_config.get();
        let session_id = Uuid::parse_str(&row.session_id).unwrap_or_else(|_| Uuid::new_v4());
        let profile = resolve_profile(Path::new(&self.config.project.root), Some(&row.role));
        let workspace_dir = row
            .worktree_path
            .as_deref()
            .filter(|p| Path::new(p).is_dir())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&self.config.project.root));
        let isolation = IsolationMode::parse(&row.isolation).unwrap_or(IsolationMode::FileLease);
        let failovers: Vec<FailoverEvent> =
            serde_json::from_str(&row.failover_history_json).unwrap_or_default();

        let report = run_subagent_loop(
            SubagentRunContext {
                config: self.config.clone(),
                swarm_cfg: swarm_cfg.clone(),
                storage: self.storage.clone(),
                bus: self.bus.clone(),
                permission_gate: self.permission_gate.clone(),
                secret_vault: self.secret_vault.clone(),
                sandbox: self.sandbox.clone(),
                llm_router: self.llm_router.clone(),
                registry: self.registry.clone(),
                blackboard: self.blackboard.clone(),
                ast_indexer: self.ast_indexer.clone(),
                mcp_manager: self.mcp_manager.clone(),
                browser_manager: self.browser_manager.clone(),
                interaction_manager: self.interaction_manager.clone(),
                pending_inputs: self.pending_inputs.clone(),
                model_pool: self.model_pool.clone(),
                file_leases: self.file_leases.clone(),
                mailbox: SwarmMailbox::new(),
                swarm_budget: SwarmTokenBudget::new(swarm_cfg.max_swarm_tokens),
                steer_queue: SteerQueue::default(),
                cancel_token,
            },
            SubagentLaunchParams {
                run_id: row.run_id,
                session_id,
                agent_id: row.agent_id,
                task_name: row.task_name,
                prompt: prompt.to_string(),
                profile: profile.clone(),
                provider: row.provider,
                model: row.model,
                think_level: profile.think_level,
                isolation,
                workspace_dir,
                worktree_id: row.worktree_id,
                depth: row.depth,
                blackboard_keys: vec![],
                extra_skills: vec![],
                owned_paths: vec![],
                initial_messages: Some(msgs),
                prior_failovers: failovers,
                wave_index: 0,
                extra_capabilities: vec![],
                wall_timeout_secs: 0,
                handoff_context: None,
                require_finish_subtask: false,
                thinking_mode: None,
                context_profile: None,
                context_limit_tokens: None,
                max_steps: None,
                inherit_full_capabilities: self.config.swarm.defaults.inherit_full_capabilities,
            },
        )
        .await;
        Ok(report)
    }
}
