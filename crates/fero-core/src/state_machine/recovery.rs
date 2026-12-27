//! Soft-Cut Thinking Interrupter, Action-Force Recovery, and Completion Guard.

use chrono::Utc;
use fero_protocol::DaemonEvent;
use serde_json::Value;

use super::prompt_builder::normalize_turn_tool_call_ids;
use super::prompt_builder::should_auto_continue;
use super::types::{LoopState, RecoveryOutcome, StreamData, TurnPrep};
use super::AgentRuntime;
use crate::context::ContextEngine;
use crate::error::Result;
use crate::llm::LlmToolCall;

impl AgentRuntime {
    pub(super) async fn handle_post_stream_recovery(
        &self,
        state: &mut LoopState,
        prep: &TurnPrep,
        stream: &mut StreamData,
        context_engine: &mut ContextEngine,
    ) -> Result<RecoveryOutcome> {
        let session_id = state.session_id;
        let turn_idx = prep.turn_idx;
        let active_cfg = self.llm_router.active_config().await;
        let _ = (&active_cfg, turn_idx);
        let agent_id = state.agent_id.as_str();
        let _ = (session_id, agent_id, context_engine);
        // Soft-Cut Thinking Interrupter: cut ONLY the looping stream, keep the first ~400 chars
        // of clean reasoning before the loop, discard the repeating tail, do NOT count as
        // EmptyResponse, and immediately launch an Action-Force Soft-Cut Recovery Turn
        // (`tool_choice: "required"` + optional thinking suppression).
        if let Some((stream_kind, loop_reason)) = stream.think_loop_reason.take() {
            stream.tool_calls.clear();
            stream.pending_arg_deltas.clear();
            state.consecutive_loop_breaks = state.consecutive_loop_breaks.saturating_add(1);
            state.consecutive_recovery_failures =
                state.consecutive_recovery_failures.saturating_add(1);
            let mut switched_to_provider: Option<String> = None;
            let mut switched_to_model: Option<String> = None;
            if state.consecutive_recovery_failures >= 3 {
                if let Some(ref fb) = active_cfg.fallback {
                    if let Ok((new_p, new_m)) = self.llm_router.set_active_model(fb, None).await {
                        switched_to_provider = Some(new_p);
                        switched_to_model = Some(new_m);
                        state.consecutive_recovery_failures = 0;
                    }
                }
            }
            crate::telemetry::emit_global(crate::telemetry::StructuredLogRecord {
                timestamp: Utc::now().to_rfc3339(),
                level: "warn".into(),
                target: "llm::think_loop_aborted".into(),
                message: format!(
                    "Soft-cut streaming repetition/budget ({stream_kind}): {loop_reason}"
                ),
                session_id: Some(state.session_id.to_string()),
                turn_id: None,
                request_id: None,
                provider: Some(stream.active_provider_id.clone()),
                model: Some(stream.active_model_id.clone()),
                duration_ms: Some(prep.turn_start.elapsed().as_millis() as u64),
                extra: None,
            });
            let _ = self
                .bus
                .emit(
                    Some(state.session_id),
                    DaemonEvent::LoopBreakerTriggered {
                        session_id: state.session_id,
                        turn: turn_idx,
                        stream_kind: stream_kind.to_string(),
                        reason: loop_reason.clone(),
                        attempt: state.consecutive_loop_breaks,
                        switched_to_provider: switched_to_provider.clone(),
                        switched_to_model: switched_to_model.clone(),
                    },
                )
                .await;
            if state.consecutive_recovery_failures < 3 || switched_to_provider.is_some() {
                state.force_think_off_next_turn = true;
                state.force_tool_choice_next_turn = true;
                state.suppress_thinking_next_turn = self.config.suppress_thinking_on_recovery;
                let clean_head: String = stream
                    .accumulated_reasoning
                    .trim()
                    .chars()
                    .take(400)
                    .collect();
                let recovery_prompt = if clean_head.is_empty() {
                    "Düşünme aşaması döngü/uzama nedeniyle kesildi. Uzun açıklama yazma ve tekrar düşünme döngüsüne girme; hemen sıradaki tek bir somut aracı çağır.".to_string()
                } else {
                    format!(
                            "[Kesilen Düşünme Özeti]: {clean_head}\n\nDüşünme aşaması döngü/uzama nedeniyle kesildi. Uzun açıklama yazma ve tekrar düşünme döngüsüne girme; hemen sıradaki tek bir somut aracı çağır."
                        )
                };
                self.append_message(
                    state.session_id,
                    "system",
                    "user",
                    &recovery_prompt,
                    &[],
                    None,
                    (recovery_prompt.len() / 4).max(1) as u64,
                )
                .await?;
                return Ok(RecoveryOutcome::ContinueNextTurn);
            }
            self.emit_loop_exit(
                state.session_id,
                &state.agent_id,
                fero_protocol::LoopExitReason::SoftCutExhausted {
                    attempts: state.consecutive_recovery_failures,
                },
            )
            .await?;
            return Ok(RecoveryOutcome::ExitLoop);
        } else {
            state.consecutive_loop_breaks = 0;
        }

        // Guarantee every tool_call_id is globally unique within the session (fixes NIM/local duplicate IDs)
        normalize_turn_tool_call_ids(&mut stream.tool_calls, &mut state.seen_call_ids);

        let total_tokens_used = stream
            .usage_prompt_tokens
            .saturating_add(stream.effective_completion_tokens);
        let msg_metadata_json = serde_json::json!({
            "provider": stream.active_provider_id,
            "model": stream.active_model_id,
            "duration_ms": stream.duration_ms,
            "prompt_tokens": stream.usage_prompt_tokens,
            "completion_tokens": stream.effective_completion_tokens,
            "total_tokens": total_tokens_used,
        })
        .to_string();

        // Persist assistant turn to SQLite (sanitize invalid JSON tool arguments so history stays valid)
        if !stream.accumulated_text.is_empty() || !stream.tool_calls.is_empty() {
            let sanitized_calls: Vec<LlmToolCall> = stream
                .tool_calls
                .iter()
                .map(|tc| {
                    let valid_args = if serde_json::from_str::<Value>(&tc.arguments).is_ok() {
                        tc.arguments.clone()
                    } else {
                        "{}".to_string()
                    };
                    LlmToolCall {
                        id: tc.id.clone(),
                        name: tc.name.clone(),
                        arguments: valid_args,
                    }
                })
                .collect();
            self.append_message_with_metadata(
                state.session_id,
                &state.agent_id,
                "assistant",
                &stream.accumulated_text,
                &sanitized_calls,
                None,
                stream.effective_completion_tokens,
                &msg_metadata_json,
            )
            .await?;
        }

        // If no tool calls, run the Autonomous Completion Guard before exiting to Completed
        if stream.tool_calls.is_empty() {
            let checklist = self
                .task_checklists
                .read()
                .await
                .get(&state.session_id)
                .cloned()
                .unwrap_or_default();
            let active_plan = self
                .active_plans
                .read()
                .await
                .get(&state.session_id)
                .cloned();
            let ledger = self
                .mutation_ledgers
                .read()
                .await
                .get(&state.session_id)
                .cloned()
                .unwrap_or_default();
            let finish_approved = self
                .finish_task_approved
                .read()
                .await
                .get(&state.session_id)
                .copied()
                .unwrap_or(false);
            let running_terminals = self
                .terminal_manager
                .as_ref()
                .map(|tm| tm.running_count(state.session_id))
                .unwrap_or(0);

            let mut continue_reason = should_auto_continue(
                &stream.accumulated_text,
                &checklist,
                running_terminals,
                state.last_turn_had_issue,
            );
            if continue_reason.is_none() && stream.finish_reason.as_deref() == Some("length") {
                continue_reason = Some(
                    "response stopped due to max output token limit (`finish_reason: length`)"
                        .into(),
                );
            }
            if continue_reason.is_none()
                && !finish_approved
                && (active_plan.is_some()
                    || !checklist.is_empty()
                    || ledger.mutated_files().len() >= 2)
            {
                continue_reason = Some(
                        "task has active plan, checklist, or multi-file mutations and requires calling `finish_task` to pass verification before exiting"
                            .into(),
                    );
            }
            if continue_reason.is_none() {
                if let Some(phrase) =
                    crate::completion_guard::detect_incomplete_intent(&stream.accumulated_text)
                {
                    continue_reason = Some(format!(
                            "response ended with mid-work intent phrase ('{phrase}') without calling a tool"
                        ));
                }
            }

            if !state.cancel_token.is_cancelled() {
                let has_open_checklist = checklist
                    .iter()
                    .any(|i| matches!(i.status.as_str(), "pending" | "in_progress"));
                let is_true_empty_or_error = stream.saw_stream_error.is_some()
                    || (stream.accumulated_text.trim().is_empty()
                        && (state.saw_any_tool_call_in_run
                            || !stream.accumulated_reasoning.trim().is_empty()
                            || active_plan.is_some()
                            || !checklist.is_empty()));

                if is_true_empty_or_error {
                    state.consecutive_empty_or_eof += 1;
                    if state.consecutive_empty_or_eof >= 2 {
                        if let Some(ref fb) = active_cfg.fallback {
                            if self.llm_router.set_active_model(fb, None).await.is_ok() {
                                state.consecutive_empty_or_eof = 0;
                                state.force_tool_choice_next_turn = true;
                                let fb_msg = "Previous model returned consecutive empty/broken responses; switched to fallback model. Continue the task by calling the next required tool.";
                                self.append_message(
                                    state.session_id,
                                    "system",
                                    "user",
                                    fb_msg,
                                    &[],
                                    None,
                                    (fb_msg.len() / 4).max(1) as u64,
                                )
                                .await?;
                                state.step += 1;
                                return Ok(RecoveryOutcome::ContinueNextTurn);
                            }
                        }
                        if state.consecutive_empty_or_eof >= 3 {
                            let exit_reason = if let Some(ref err) = stream.saw_stream_error {
                                fero_protocol::LoopExitReason::StreamError {
                                    message: err.clone(),
                                }
                            } else {
                                fero_protocol::LoopExitReason::EmptyResponseExhausted
                            };
                            self.emit_loop_exit(state.session_id, &state.agent_id, exit_reason)
                                .await?;
                            return Ok(RecoveryOutcome::ExitLoop);
                        }
                    }
                    if state.consecutive_nudges_without_progress < state.max_nudges {
                        state.consecutive_nudges_without_progress += 1;
                        state.force_tool_choice_next_turn = true;
                        state.suppress_thinking_next_turn =
                            self.config.suppress_thinking_on_recovery;
                        let reason = if let Some(ref err) = stream.saw_stream_error {
                            format!("stream ended with error: {err}")
                        } else {
                            "model returned empty response without calling a tool".to_string()
                        };
                        let _ = self
                            .bus
                            .emit(
                                Some(state.session_id),
                                DaemonEvent::CompletionNudge {
                                    session_id: state.session_id,
                                    nudge_count: state.consecutive_nudges_without_progress,
                                    max_nudges: state.max_nudges,
                                    reason: reason.clone(),
                                },
                            )
                            .await;
                        let nudge = if has_open_checklist || active_plan.is_some() {
                            "Açıklama/niyet metni yazma. Doğrudan bir sonraki dosya yazma, düzenleme veya komut aracını çağır.".to_string()
                        } else {
                            "Son yanıtın boş kaldı. Hemen sıradaki somut aracı çağır veya doğrulamayı tamamla.".to_string()
                        };
                        self.append_message(
                            state.session_id,
                            "system",
                            "user",
                            &nudge,
                            &[],
                            None,
                            (nudge.len() / 4).max(1) as u64,
                        )
                        .await?;
                        state.step += 1;
                        return Ok(RecoveryOutcome::ContinueNextTurn);
                    }
                    let exit_reason = if let Some(ref err) = stream.saw_stream_error {
                        fero_protocol::LoopExitReason::StreamError {
                            message: err.clone(),
                        }
                    } else {
                        fero_protocol::LoopExitReason::EmptyResponseExhausted
                    };
                    self.emit_loop_exit(state.session_id, &state.agent_id, exit_reason)
                        .await?;
                    return Ok(RecoveryOutcome::ExitLoop);
                }

                // Non-empty text response: reset empty counter (NarrationWithoutTool is NOT EmptyResponse!)
                state.consecutive_empty_or_eof = 0;

                if let Some(reason) = continue_reason {
                    if state.consecutive_nudges_without_progress < state.max_nudges {
                        state.consecutive_nudges_without_progress += 1;
                        state.consecutive_recovery_failures =
                            state.consecutive_recovery_failures.saturating_add(1);
                        state.force_tool_choice_next_turn = true;
                        state.suppress_thinking_next_turn =
                            self.config.suppress_thinking_on_recovery;
                        let _ = self
                            .bus
                            .emit(
                                Some(state.session_id),
                                DaemonEvent::CompletionNudge {
                                    session_id: state.session_id,
                                    nudge_count: state.consecutive_nudges_without_progress,
                                    max_nudges: state.max_nudges,
                                    reason: format!("NarrationWithoutTool: {reason}"),
                                },
                            )
                            .await;
                        crate::telemetry::emit_global(crate::telemetry::StructuredLogRecord {
                            timestamp: Utc::now().to_rfc3339(),
                            level: "info".into(),
                            target: "agent::auto_continue".into(),
                            message: format!(
                                "Action-Force NarrationWithoutTool recovery ({}/{}): {reason}",
                                state.consecutive_nudges_without_progress, state.max_nudges
                            ),
                            session_id: Some(state.session_id.to_string()),
                            turn_id: None,
                            request_id: None,
                            provider: None,
                            model: None,
                            duration_ms: None,
                            extra: Some(serde_json::json!({ "reason": reason })),
                        });
                        // NEVER mention `finish_task` while checklist items or work remain incomplete!
                        let nudge = if has_open_checklist || running_terminals > 0 {
                            "Açıklama/niyet metni yazma. Doğrudan bir sonraki dosya yazma, düzenleme veya komut aracını çağır.".to_string()
                        } else if !finish_approved
                            && (active_plan.is_some()
                                || !checklist.is_empty()
                                || ledger.mutated_files().len() >= 2)
                        {
                            "Tüm maddeler tamamlandıysa testlerin geçtiğini doğrula ve `finish_task` aracını çağır; hâlâ eksik iş varsa doğrudan sonraki dosya/komut aracını çağır.".to_string()
                        } else {
                            "Açıklama/niyet metni yazma. Doğrudan bir sonraki dosya yazma, düzenleme veya komut aracını çağır.".to_string()
                        };
                        self.append_message(
                            state.session_id,
                            "system",
                            "user",
                            &nudge,
                            &[],
                            None,
                            (nudge.len() / 4).max(1) as u64,
                        )
                        .await?;
                        state.last_turn_had_issue = false;
                        state.step += 1;
                        return Ok(RecoveryOutcome::ContinueNextTurn);
                    }
                    let pending_items: Vec<String> = checklist
                        .iter()
                        .filter(|i| matches!(i.status.as_str(), "pending" | "in_progress"))
                        .map(|i| i.title.clone())
                        .collect();
                    self.emit_loop_exit(
                        state.session_id,
                        &state.agent_id,
                        fero_protocol::LoopExitReason::MaxNudgesReached {
                            nudges: state.consecutive_nudges_without_progress,
                            pending_items,
                        },
                    )
                    .await?;
                    return Ok(RecoveryOutcome::ExitLoop);
                }
            }

            if stream.accumulated_text.trim().is_empty() {
                self.emit_loop_exit(
                    state.session_id,
                    &state.agent_id,
                    fero_protocol::LoopExitReason::EmptyResponseExhausted,
                )
                .await?;
                return Ok(RecoveryOutcome::ExitLoop);
            }

            self.bus
                .emit(
                    Some(state.session_id),
                    DaemonEvent::MessageCompleted {
                        agent_id: state.agent_id.clone(),
                        message: stream.accumulated_text.clone(),
                        finish_reason: stream.finish_reason.clone(),
                        provider: Some(stream.active_provider_id.clone()),
                        model: Some(stream.active_model_id.clone()),
                        duration_ms: Some(stream.duration_ms),
                        prompt_tokens: Some(stream.usage_prompt_tokens),
                        completion_tokens: Some(stream.effective_completion_tokens),
                        total_tokens: Some(total_tokens_used),
                    },
                )
                .await?;

            let clean_exit = if finish_approved {
                fero_protocol::LoopExitReason::FinishTaskApproved
            } else {
                fero_protocol::LoopExitReason::DirectAnswerComplete
            };
            self.emit_loop_exit(state.session_id, &state.agent_id, clean_exit)
                .await?;
            return Ok(RecoveryOutcome::ExitLoop);
        }

        Ok(RecoveryOutcome::ProceedToTools(std::mem::take(
            &mut stream.tool_calls,
        )))
    }
}
