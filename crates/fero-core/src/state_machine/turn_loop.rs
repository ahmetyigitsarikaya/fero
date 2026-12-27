//! Main ReAct agent loop and turn orchestration for `AgentRuntime`.

use fero_protocol::{AgentState, DaemonEvent};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::compaction_bridge::{prune_rolling_vision_frames, strip_images_from_messages};
use crate::error::Result;
use crate::llm::{LlmMessage, LlmToolCall};

use super::AgentRuntime;

impl AgentRuntime {
    pub(super) async fn run_agent_loop_with_modality(
        &self,
        session_id: Uuid,
        agent_id: &str,
        user_prompt: &str,
        cancel_token: CancellationToken,
        modality: fero_protocol::InputModality,
    ) -> Result<()> {
        // Hydrate crash-safe persisted plan, checklist, and mutation ledger if resuming a session.
        self.hydrate_session_runtime_state(session_id).await;

        // Create a shadow Time Machine checkpoint before starting this user turn (never touches .git).
        if let Some(ref cm) = self.checkpoint_manager {
            let turn_idx = cm
                .list_checkpoints(session_id)
                .map(|v| (v.len() + 1) as u32)
                .unwrap_or(1);
            let label: String = user_prompt.chars().take(72).collect();
            if let Err(err) = cm.create_checkpoint(session_id, turn_idx, label.trim()) {
                tracing::warn!(%session_id, error = %err, "failed to create shadow turn checkpoint");
            }
        }

        // Persist the user message and emit UserMessage event so session.history restores prompts cleanly.
        self.append_message(
            session_id,
            agent_id,
            "user",
            user_prompt,
            &[],
            None,
            (user_prompt.len() / 4).max(1) as u64,
        )
        .await?;
        self.bus
            .emit(
                Some(session_id),
                DaemonEvent::UserMessage {
                    agent_id: agent_id.into(),
                    content: user_prompt.into(),
                },
            )
            .await?;

        // Run on_user_prompt hooks
        let _ = self
            .hooks
            .execute(
                crate::hooks::HookPoint::OnUserPrompt,
                serde_json::json!({ "session_id": session_id, "agent_id": agent_id, "prompt": user_prompt }),
            )
            .await;

        let is_chitchat =
            crate::context::tool_projector::ScopedToolProjector::is_chitchat_prompt(user_prompt);
        let all_skills = self
            .registry
            .list(Some(fero_protocol::CapabilityKind::Skill), None)
            .await
            .unwrap_or_default();
        let skill_index = crate::registry::SkillIndex::from_descriptors(&all_skills);
        let total_skills_count = skill_index.len();
        let suggested_skill_names: Vec<String> = if is_chitchat {
            Vec::new()
        } else {
            skill_index
                .top_k(user_prompt, 5)
                .into_iter()
                .map(|m| m.name)
                .collect()
        };
        let capabilities = if is_chitchat {
            Vec::new()
        } else {
            self.registry.search(user_prompt, 20).await?
        };

        let voice_note = if modality == fero_protocol::InputModality::Voice {
            Some("Voice Mode: reply concisely in 2-4 spoken sentences; summarize results instead of reading code/JSON.")
        } else {
            None
        };
        let session_kind = self
            .storage
            .get_session_kind(session_id)
            .await
            .unwrap_or_default();
        let is_interaction_app = session_kind == fero_protocol::SessionKind::InteractionApp;
        if is_interaction_app {
            if let Some(ref im) = self.interaction_manager {
                im.set_enabled(true).await;
                if im.config().default_mode == fero_protocol::InteractionMode::Off {
                    im.set_mode(fero_protocol::InteractionMode::Guide).await;
                }
            }
        }
        let tools = self.build_tool_definitions(&capabilities).await?;
        let fi_tool_count = tools.iter().filter(|t| t.name.starts_with("fi_")).count();
        if is_interaction_app && fi_tool_count == 0 {
            tracing::error!(
                session_id = %session_id,
                "InteractionApp session started with 0 fi_* tools in LlmRequest.tools!"
            );
        } else {
            tracing::info!(
                session_id = %session_id,
                is_interaction_app,
                fi_tool_count,
                total_tools = tools.len(),
                "Main agent tool definitions prepared"
            );
        }

        // Transition: Planning -> Running
        self.emit_state_change(
            Some(session_id),
            agent_id,
            AgentState::Planning,
            AgentState::Running,
            None,
        )
        .await?;
        let base_turns = self.config.max_agent_turns.max(1) as usize;
        let max_nudges = self.config.max_nudges.max(1);
        let mut state = super::types::LoopState {
            step: 0,
            total_iterations: 0,
            step_warning_sent: false,
            consecutive_nudges_without_progress: 0,
            consecutive_empty_or_eof: 0,
            saw_any_tool_call_in_run: false,
            last_turn_had_issue: false,
            consecutive_loop_breaks: 0,
            consecutive_recovery_failures: 0,
            consecutive_stall_retries: 0,
            force_think_off_next_turn: false,
            force_tool_choice_next_turn: false,
            suppress_thinking_next_turn: false,
            seen_call_ids: std::collections::HashSet::new(),
            per_file_edit_failures: std::collections::HashMap::new(),
            per_file_read_repeats: std::collections::HashMap::new(),
            strategy_recovery_injected: std::collections::HashSet::new(),
            cancel_token: cancel_token.clone(),
            modality,
            session_id,
            agent_id: agent_id.to_string(),
            base_turns,
            max_nudges,
        };
        {
            self.finish_task_approved
                .write()
                .await
                .insert(session_id, false);
            let started_at_ms = crate::swarm::timer::now_epoch_ms();
            self.session_timers
                .write()
                .await
                .insert(session_id, (started_at_ms, std::time::Instant::now()));
            let _ = self
                .bus
                .emit(
                    Some(session_id),
                    DaemonEvent::TaskTimerUpdated {
                        session_id,
                        started_at_ms,
                        ended_at_ms: None,
                        duration_ms: None,
                        budget_secs: self.config.task_wall_timeout_secs,
                    },
                )
                .await;
        }

        let model_context_window = self.llm_router.active_context_window().await;
        let (initial_budget, _) = self.config.context.to_budget(model_context_window);
        let mut context_engine =
            crate::context::ContextEngine::new(crate::context::ContextEngineInit {
                session_id,
                fero_dir: std::path::PathBuf::from(&self.config.project.fero_dir),
                workspace_root: self.config.project.root.clone(),
                session_kind: session_kind.clone(),
                config: self.config.context.clone(),
                budget: initial_budget,
                model_context_window,
                thinking: self.config.thinking.clone(),
                custom_instructions: voice_note,
            });
        context_engine.set_skill_context(total_skills_count, suggested_skill_names);
        context_engine.set_user_prompt(user_prompt);

        loop {
            if cancel_token.is_cancelled() {
                self.emit_loop_exit(
                    session_id,
                    agent_id,
                    fero_protocol::LoopExitReason::UserCancelled,
                )
                .await?;
                return Ok(());
            }

            let has_active_plan_or_checklist = {
                let p = self.active_plans.read().await.contains_key(&session_id);
                let c = self
                    .task_checklists
                    .read()
                    .await
                    .get(&session_id)
                    .is_some_and(|v| !v.is_empty());
                p || c
            };
            let effective_max_steps = if has_active_plan_or_checklist {
                state.base_turns.max(60)
            } else {
                state.base_turns
            };
            let hard_iteration_cap = effective_max_steps.saturating_add(20);
            if state.step >= effective_max_steps || state.total_iterations >= hard_iteration_cap {
                let remaining_items: Vec<String> = self
                    .task_checklists
                    .read()
                    .await
                    .get(&session_id)
                    .map(|items| {
                        items
                            .iter()
                            .filter(|i| matches!(i.status.as_str(), "pending" | "in_progress"))
                            .map(|i| i.title.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                self.emit_loop_exit(
                    session_id,
                    agent_id,
                    fero_protocol::LoopExitReason::MaxStepsReached {
                        step: state.step,
                        limit: effective_max_steps,
                        remaining_items,
                    },
                )
                .await?;
                return Ok(());
            }
            if !state.step_warning_sent && effective_max_steps.saturating_sub(state.step) == 5 {
                state.step_warning_sent = true;
                let warn_msg = "Warning: 5 steps remaining before max_steps limit. Finalize any pending edits, run verification tests, and call `finish_task`.";
                self.append_message(
                    session_id,
                    "system",
                    "user",
                    warn_msg,
                    &[],
                    None,
                    (warn_msg.len() / 4).max(1) as u64,
                )
                .await?;
            }
            state.total_iterations += 1;
            let turn_idx = state.step;

            // Auto-compaction check before each LLM call
            let _ = self.maybe_compact(session_id).await?;

            // Load active (uncompacted) message history from SQLite and prune superseded artifacts
            let active_rows = self.storage.get_active_messages(session_id).await?;
            let mut messages: Vec<LlmMessage> = active_rows
                .into_iter()
                .map(|row| {
                    let role = row["role"].as_str().unwrap_or("user").to_string();
                    let content = row["content"].as_str().map(|s| s.to_string());
                    let tool_calls: Vec<LlmToolCall> =
                        serde_json::from_value(row["tool_calls"].clone()).unwrap_or_default();
                    let tool_call_id = row["tool_call_id"].as_str().map(|s| s.to_string());
                    LlmMessage {
                        role,
                        content,
                        tool_calls,
                        tool_call_id,
                        images: vec![],
                    }
                })
                .collect();
            let _pruned_count = crate::compaction::prune_superseded_artifacts(&mut messages);

            // Vision Loop + Rolling Vision: attach queued screenshot images and prune older frames
            // beyond `rolling_vision_max_frames` (default 1) so context never bloats with stale images.
            let queued_images = {
                let mut q = self.pending_vision_images.write().await;
                q.remove(&session_id).unwrap_or_default()
            };
            if !queued_images.is_empty() {
                let max_frames = self.config.interaction.rolling_vision_max_frames.max(1);
                prune_rolling_vision_frames(&mut messages, max_frames.saturating_sub(1));
                messages.push(LlmMessage {
                    role: "user".into(),
                    content: Some(
                        "Live screenshot attached. Inspect the rendered layout, spacing, contrast, and UI state before proceeding."
                            .into(),
                    ),
                    tool_calls: vec![],
                    tool_call_id: None,
                    images: queued_images,
                });
            }

            let active_cfg = self.llm_router.active_config().await;
            let active_ctx = active_cfg
                .context_window
                .unwrap_or(self.config.max_context_tokens);
            let completion_max_tokens = (active_ctx / 2).clamp(2048, 16384);
            let active_provider_id = active_cfg.id.clone();
            let active_model_id = active_cfg.model.clone();
            let mut stripped_images_this_turn = false;

            // Pre-flight vision check: if the active model does not support vision, strip images
            // cleanly before sending so text-only models never fail on `image_url`, and notify user.
            let turn_has_images = messages.iter().any(|m| !m.images.is_empty());
            if turn_has_images
                && !crate::llm::catalog::model_supports_vision(active_cfg.kind, &active_model_id)
            {
                strip_images_from_messages(
                    &mut messages,
                    "[Görsel eki çıkarıldı: seçili model görsel desteklemiyor, metin modunda devam et.]",
                );
                stripped_images_this_turn = true;
                let notice = format!(
                    "> ℹ️ **Metin moduna geçildi:** `{active_model_id}` görsel desteklemediği için ekran görüntüsü çıkarıldı ve metin modunda devam ediliyor.\n\n"
                );
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::TokenDelta {
                            agent_id: agent_id.into(),
                            delta: notice.clone(),
                        },
                    )
                    .await;
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::LogEntry {
                            level: "warn".into(),
                            message: notice.trim().to_string(),
                        },
                    )
                    .await;
            }
            let meta = crate::llm::infer_model_metadata(
                active_cfg.kind,
                active_cfg.preset.as_deref(),
                &active_model_id,
            );
            let supports_thinking = active_cfg
                .supports_thinking
                .unwrap_or(meta.supports_thinking);
            let mut active_think = if !supports_thinking || state.force_think_off_next_turn {
                fero_protocol::ThinkLevel::Off
            } else {
                self.llm_router.think_level().await
            };
            if supports_thinking
                && !meta.supported_think_levels.is_empty()
                && !meta.supported_think_levels.contains(&active_think)
            {
                active_think = meta
                    .supported_think_levels
                    .last()
                    .copied()
                    .unwrap_or(fero_protocol::ThinkLevel::Off);
            }
            state.force_think_off_next_turn = false;
            let turn_start = std::time::Instant::now();

            let interaction_mode = self
                .interaction_manager
                .as_ref()
                .map(|im| im.config().default_mode);
            let (projected_tools, est_active_tokens, hard_reset_info) =
                context_engine.prepare_request(tools.clone(), &mut messages, interaction_mode);
            if let Some((before_tokens, after_tokens)) = hard_reset_info {
                let _ = self
                    .bus
                    .broadcast_live(
                        Some(session_id),
                        DaemonEvent::ContextHardReset {
                            agent_id: agent_id.into(),
                            before_tokens,
                            after_tokens,
                        },
                    )
                    .await;
            }

            let turn_tool_choice_required =
                state.force_tool_choice_next_turn && !projected_tools.is_empty();
            let turn_suppress_thinking = state.suppress_thinking_next_turn;
            state.force_tool_choice_next_turn = false;
            state.suppress_thinking_next_turn = false;

            let mut prep = super::types::TurnPrep {
                messages,
                projected_tools,
                completion_max_tokens,
                active_provider_id,
                active_model_id,
                active_think,
                stripped_images_this_turn,
                turn_start,
                turn_tool_choice_required,
                turn_suppress_thinking,
                est_active_tokens,
                turn_idx,
            };

            let mut stream_data = match self
                .execute_stream_turn(&mut state, &mut prep, &mut context_engine)
                .await?
            {
                super::types::StreamOutcome::Done(d) => *d,
                super::types::StreamOutcome::ContinueNextTurn => continue,
                super::types::StreamOutcome::ExitLoop => return Ok(()),
            };

            let tool_calls = match self
                .handle_post_stream_recovery(
                    &mut state,
                    &prep,
                    &mut stream_data,
                    &mut context_engine,
                )
                .await?
            {
                super::types::RecoveryOutcome::ProceedToTools(tcs) => tcs,
                super::types::RecoveryOutcome::ContinueNextTurn => continue,
                super::types::RecoveryOutcome::ExitLoop => return Ok(()),
            };

            let Some(turn_had_only_schema_errors) = self
                .execute_turn_tool_calls(
                    &mut state,
                    tool_calls,
                    &stream_data.stream_snapshots,
                    &mut context_engine,
                )
                .await?
            else {
                return Ok(());
            };

            if !turn_had_only_schema_errors {
                state.step += 1;
            }
        }
    }

    pub(super) async fn emit_loop_exit(
        &self,
        session_id: Uuid,
        agent_id: &str,
        reason: fero_protocol::LoopExitReason,
    ) -> Result<()> {
        if let Some((started_at_ms, started_inst)) =
            self.session_timers.write().await.remove(&session_id)
        {
            let _ = self
                .bus
                .emit(
                    Some(session_id),
                    DaemonEvent::TaskTimerUpdated {
                        session_id,
                        started_at_ms,
                        ended_at_ms: Some(crate::swarm::timer::now_epoch_ms()),
                        duration_ms: Some(started_inst.elapsed().as_millis() as u64),
                        budget_secs: self.config.task_wall_timeout_secs,
                    },
                )
                .await;
        }
        match &reason {
            fero_protocol::LoopExitReason::FinishTaskApproved
            | fero_protocol::LoopExitReason::DirectAnswerComplete => {
                self.emit_state_change(
                    Some(session_id),
                    agent_id,
                    AgentState::Running,
                    AgentState::Completed,
                    None,
                )
                .await?;
            }
            fero_protocol::LoopExitReason::UserCancelled => {
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::LoopExited {
                            session_id,
                            reason: reason.clone(),
                        },
                    )
                    .await;
                self.emit_state_change(
                    Some(session_id),
                    agent_id,
                    AgentState::Running,
                    AgentState::Cancelled,
                    Some("cancelled by user".into()),
                )
                .await?;
            }
            _ => {
                let msg = format!("Agent loop stopped: {:?}", reason);
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::LoopExited {
                            session_id,
                            reason: reason.clone(),
                        },
                    )
                    .await;
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::LogEntry {
                            level: "warn".into(),
                            message: msg.clone(),
                        },
                    )
                    .await;
                self.emit_state_change(
                    Some(session_id),
                    agent_id,
                    AgentState::Running,
                    AgentState::Completed,
                    Some(msg),
                )
                .await?;
            }
        }
        Ok(())
    }
}
