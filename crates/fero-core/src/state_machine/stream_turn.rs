//! LLM stream connection, fallback, chunk assembly, and stall watchdog.

use fero_protocol::{ActionKind, AgentState, DaemonEvent, PermissionDecision};
use futures_util::StreamExt;
use uuid::Uuid;

use super::compaction_bridge::strip_images_from_messages;
use super::types::{builtin_tools, LoopState, StreamData, StreamOutcome, TurnPrep};
use super::AgentRuntime;
use crate::context::ContextEngine;
use crate::error::Result;
use crate::llm::{LlmChunk, LlmRequest, LlmToolCall};

impl AgentRuntime {
    pub(super) async fn execute_stream_turn(
        &self,
        state: &mut LoopState,
        prep: &mut TurnPrep,
        context_engine: &mut ContextEngine,
    ) -> Result<StreamOutcome> {
        let mut active_provider_id = prep.active_provider_id.clone();
        let mut active_model_id = prep.active_model_id.clone();
        let active_think = prep.active_think;
        let mut active_cfg = self.llm_router.active_config().await;
        let mut first_token_at: Option<std::time::Instant> = None;
        let mut usage_prompt_tokens: u64 = 0;
        let mut usage_completion_tokens: u64 = 0;
        let session_id = state.session_id;
        let agent_id = state.agent_id.as_str();
        let _ = (session_id, agent_id);
        let mut tried_models: Vec<(String, String)> =
            vec![(active_provider_id.clone(), active_model_id.clone())];

        let mut stream = {
            let mut stream_attempt: u32 = 0;
            loop {
                let req_try = LlmRequest {
                    model: active_model_id.clone(),
                    system: Some(context_engine.immutable_prefix.clone()),
                    messages: prep.messages.clone(),
                    tools: prep.projected_tools.clone(),
                    temperature: 0.2,
                    max_tokens: prep.completion_max_tokens,
                    stream: true,
                    think_level: active_think,
                    max_thinking_tokens: Some(
                        context_engine
                            .thinking
                            .effective_max_thinking_tokens(active_think),
                    ),
                    tool_choice_required: prep.turn_tool_choice_required,
                    suppress_thinking: prep.turn_suppress_thinking,
                };
                let res = tokio::select! {
                    _ = state.cancel_token.cancelled() => {
                        self.emit_loop_exit(
                            state.session_id,
                            &state.agent_id,
                            fero_protocol::LoopExitReason::UserCancelled,
                        )
                        .await?;
                        return Ok(StreamOutcome::ExitLoop);
                    }
                    res = self.llm_router.complete_stream(req_try) => res,
                };
                match res {
                    Ok(s) => break s,
                    Err(err) => {
                        stream_attempt += 1;
                        let err_str = err.to_string();
                        let _ = self
                                .bus
                                .emit(
                                    Some(state.session_id),
                                    DaemonEvent::LogEntry {
                                        level: "warn".into(),
                                        message: format!(
                                            "LLM stream connect error (attempt {stream_attempt}/3): {err_str}"
                                        ),
                                    },
                                )
                                .await;

                        let has_images_now = prep.messages.iter().any(|m| !m.images.is_empty());
                        let err_lc = err_str.to_ascii_lowercase();
                        let looks_like_vision_or_safety_err = err_lc.contains("safety screening")
                            || err_lc.contains("image")
                            || err_lc.contains("vision")
                            || err_lc.contains("multimodal")
                            || err_lc.contains("503");

                        // 1) Try switching to a fallback model (explicit fallback or another enabled model)
                        let mut recovered = false;
                        if stream_attempt >= 1 && !state.cancel_token.is_cancelled() {
                            if let Some((fb_prov, fb_model)) = self
                                .llm_router
                                .pick_fallback_candidate(
                                    &active_provider_id,
                                    &active_model_id,
                                    has_images_now && looks_like_vision_or_safety_err,
                                )
                                .await
                            {
                                if !tried_models
                                    .iter()
                                    .any(|(p, m)| p == &fb_prov && m == &fb_model)
                                {
                                    if let Ok((new_p, new_m)) = self
                                        .llm_router
                                        .set_active_model(&fb_prov, Some(fb_model.clone()))
                                        .await
                                    {
                                        let prev_model = active_model_id.clone();
                                        active_cfg = self.llm_router.active_config().await;
                                        active_provider_id = new_p.clone();
                                        active_model_id = new_m.clone();
                                        tried_models.push((new_p.clone(), new_m.clone()));

                                        let mut text_mode_suffix = "";
                                        if has_images_now
                                            && !crate::llm::catalog::model_supports_vision(
                                                active_cfg.kind,
                                                &active_model_id,
                                            )
                                        {
                                            strip_images_from_messages(
                                                    &mut prep.messages,
                                                    "[Görsel eki çıkarıldı: fallback model görsel desteklemiyor, metin modunda devam et.]",
                                                );
                                            prep.stripped_images_this_turn = true;
                                            text_mode_suffix = " (Görsel desteği olmadığı için metin modunda devam ediliyor.)";
                                        }

                                        let _ = self
                                            .bus
                                            .emit(
                                                Some(state.session_id),
                                                DaemonEvent::ModelChanged {
                                                    provider: new_p.clone(),
                                                    model: new_m.clone(),
                                                    think_level: active_think,
                                                },
                                            )
                                            .await;
                                        let notice = format!(
                                                "\n> ⚠️ **Model geçişi:** `{prev_model}` geçici olarak yanıt veremedi; otomatik olarak `{new_p}/{new_m}` modeline geçildi.{text_mode_suffix}\n\n"
                                            );
                                        let _ = self
                                            .bus
                                            .emit(
                                                Some(state.session_id),
                                                DaemonEvent::TokenDelta {
                                                    agent_id: state.agent_id.clone(),
                                                    delta: notice.clone(),
                                                },
                                            )
                                            .await;
                                        let _ = self
                                            .bus
                                            .emit(
                                                Some(state.session_id),
                                                DaemonEvent::LogEntry {
                                                    level: "warn".into(),
                                                    message: notice.trim().to_string(),
                                                },
                                            )
                                            .await;
                                        recovered = true;
                                    }
                                }
                            }
                        }

                        // 2) If still failing with images attached, strip images and retry in text-only mode
                        if !recovered
                            && has_images_now
                            && !prep.stripped_images_this_turn
                            && !state.cancel_token.is_cancelled()
                        {
                            strip_images_from_messages(
                                    &mut prep.messages,
                                    "[Ekran görüntüsü görsel servisi/model hatası nedeniyle çıkarıldı; metin ve DOM snapshot ile devam et.]",
                                );
                            prep.stripped_images_this_turn = true;
                            let notice = "\n> ⚠️ **Metin moduna geçildi:** Görsel işleme/güvenlik servisi geçici olarak yanıt vermediği için ekran görüntüsü çıkarıldı ve metin modunda devam ediliyor.\n\n";
                            let _ = self
                                .bus
                                .emit(
                                    Some(state.session_id),
                                    DaemonEvent::TokenDelta {
                                        agent_id: state.agent_id.clone(),
                                        delta: notice.into(),
                                    },
                                )
                                .await;
                            let _ = self
                                .bus
                                .emit(
                                    Some(state.session_id),
                                    DaemonEvent::LogEntry {
                                        level: "warn".into(),
                                        message: notice.trim().to_string(),
                                    },
                                )
                                .await;
                            recovered = true;
                        }

                        if (recovered || stream_attempt < 3) && !state.cancel_token.is_cancelled() {
                            let backoff = if recovered {
                                std::time::Duration::from_millis(200)
                            } else {
                                std::time::Duration::from_secs(
                                    1u64 << (stream_attempt.saturating_sub(1)).min(2),
                                )
                            };
                            tokio::select! {
                                _ = state.cancel_token.cancelled() => {
                                    self.emit_loop_exit(
                                        state.session_id,
                                        &state.agent_id,
                                        fero_protocol::LoopExitReason::UserCancelled,
                                    )
                                    .await?;
                                    return Ok(StreamOutcome::ExitLoop);
                                }
                                _ = tokio::time::sleep(backoff) => {}
                            }
                            continue;
                        }
                        self.emit_loop_exit(
                            state.session_id,
                            &state.agent_id,
                            fero_protocol::LoopExitReason::StreamError { message: err_str },
                        )
                        .await?;
                        return Ok(StreamOutcome::ExitLoop);
                    }
                }
            }
        };
        let mut tool_calls: Vec<LlmToolCall> = Vec::new();
        let mut accumulated_text = String::new();
        let mut accumulated_reasoning = String::new();
        let mut finish_reason: Option<String> = None;
        let mut saw_stream_error: Option<String> = None;
        let mut loop_detector = crate::llm::RepetitionLoopDetector::new()
            .with_max_reasoning_tokens(self.config.max_reasoning_tokens);
        let mut think_loop_reason: Option<(String, String)> = None;
        let mut stream_stalled_reason: Option<(u64, bool)> = None;
        let mut speech_handle = if let Some(ref vm) = self.voice_manager {
            vm.start_speech_session(state.session_id, Uuid::new_v4().to_string())
                .await
        } else {
            None
        };
        let base_stall_secs = self.config.stream_stall_timeout_sec.max(5);
        let tool_call_stall_secs = self
            .config
            .tool_call_stall_timeout_secs
            .max(base_stall_secs);
        let mut last_delta_emit = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_millis(120))
            .unwrap_or_else(std::time::Instant::now);
        let mut pending_arg_deltas: std::collections::HashMap<usize, String> =
            std::collections::HashMap::new();
        let mut last_disk_checkpoint = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_millis(600))
            .unwrap_or_else(std::time::Instant::now);
        let mut stream_snapshots: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();

        loop {
            let next_chunk = tokio::select! {
                _ = state.cancel_token.cancelled() => {
                    if !accumulated_text.is_empty() {
                        let dur_ms = prep.turn_start.elapsed().as_millis() as u64;
                        let est_comp = (accumulated_text.len() / 4).max(1) as u64;
                        let total_tok = usage_prompt_tokens.saturating_add(est_comp);
                        let meta_str = serde_json::json!({
                            "provider": active_provider_id,
                            "model": active_model_id,
                            "duration_ms": dur_ms,
                            "prompt_tokens": usage_prompt_tokens,
                            "completion_tokens": est_comp,
                            "total_tokens": total_tok,
                        })
                        .to_string();
                        let _ = self
                            .append_message_with_metadata(
                                state.session_id,
                                &state.agent_id,
                                "assistant",
                                &accumulated_text,
                                &[],
                                None,
                                est_comp,
                                &meta_str,
                            )
                            .await;
                        let _ = self
                            .bus
                            .emit(
                                Some(state.session_id),
                                DaemonEvent::MessageCompleted {
                                    agent_id: state.agent_id.clone(),
                                    message: accumulated_text,
                                    finish_reason: Some("cancelled".into()),
                                    provider: Some(active_provider_id),
                                    model: Some(active_model_id),
                                    duration_ms: Some(dur_ms),
                                    prompt_tokens: Some(usage_prompt_tokens),
                                    completion_tokens: Some(est_comp),
                                    total_tokens: Some(total_tok),
                                },
                            )
                            .await;
                    }
                    self.emit_state_change(
                        Some(state.session_id),
                        &state.agent_id,
                        AgentState::Running,
                        AgentState::Cancelled,
                        Some("cancelled by user".into()),
                    )
                    .await?;
                    return Ok(StreamOutcome::ExitLoop);
                }
                item = tokio::time::timeout(
                    std::time::Duration::from_secs(if !tool_calls.is_empty() || first_token_at.is_none() {
                        tool_call_stall_secs
                    } else {
                        base_stall_secs
                    }),
                    stream.next(),
                ) => {
                    match item {
                        Ok(opt) => opt,
                        Err(_) => {
                            let waited = if !tool_calls.is_empty() || first_token_at.is_none() {
                                tool_call_stall_secs
                            } else {
                                base_stall_secs
                            };
                            stream_stalled_reason = Some((waited, !tool_calls.is_empty()));
                            break;
                        }
                    }
                }
            };

            let Some(chunk) = next_chunk else {
                break;
            };

            let chunk_val = match chunk {
                Ok(c) => c,
                Err(e) => {
                    saw_stream_error = Some(e.to_string());
                    break;
                }
            };
            match chunk_val {
                LlmChunk::TextDelta { text } => {
                    if first_token_at.is_none() {
                        first_token_at = Some(std::time::Instant::now());
                    }
                    if let Some(reason) = loop_detector.push(&text) {
                        think_loop_reason = Some(("text".to_string(), reason));
                        break;
                    }
                    accumulated_text.push_str(&text);
                    if let Some(ref mut sh) = speech_handle {
                        sh.push_delta(&text).await;
                    }
                    self.bus
                        .emit(
                            Some(state.session_id),
                            DaemonEvent::TokenDelta {
                                agent_id: state.agent_id.clone(),
                                delta: text,
                            },
                        )
                        .await?;
                }
                LlmChunk::ReasoningDelta { text } => {
                    if first_token_at.is_none() {
                        first_token_at = Some(std::time::Instant::now());
                    }
                    if let Some(trigger) = loop_detector.observe_reasoning(&text) {
                        let reason = match trigger {
                                crate::llm::stream_normalizer::LoopBreakerTrigger::RepetitionLoop(r) => r,
                                crate::llm::stream_normalizer::LoopBreakerTrigger::ReasoningBudgetExceeded => {
                                    format!(
                                        "Reasoning token budget exceeded ({} tokens)",
                                        self.config.max_reasoning_tokens
                                    )
                                }
                            };
                        think_loop_reason = Some(("reasoning".to_string(), reason));
                        break;
                    }
                    accumulated_reasoning.push_str(&text);
                    self.bus
                        .emit(
                            Some(state.session_id),
                            DaemonEvent::ReasoningDelta {
                                agent_id: state.agent_id.clone(),
                                delta: text,
                            },
                        )
                        .await?;
                }
                LlmChunk::ToolCallDelta {
                    index,
                    name,
                    arguments,
                } => {
                    if first_token_at.is_none() {
                        first_token_at = Some(std::time::Instant::now());
                    }
                    // Guard against malformed huge indices causing OOM
                    let idx = (index as usize).min(64);
                    if tool_calls.len() <= idx {
                        tool_calls.resize(
                            idx + 1,
                            LlmToolCall {
                                id: format!("call_{idx}"),
                                name: String::new(),
                                arguments: String::new(),
                            },
                        );
                    }
                    if !name.is_empty() {
                        tool_calls[idx].name = name;
                    }
                    tool_calls[idx].arguments.push_str(&arguments);

                    let tc_name = tool_calls[idx].name.clone();
                    if !arguments.is_empty()
                        && matches!(
                            tc_name.as_str(),
                            builtin_tools::WRITE_FILE
                                | builtin_tools::APPEND_FILE
                                | builtin_tools::EDIT_FILE
                        )
                    {
                        pending_arg_deltas
                            .entry(idx)
                            .or_default()
                            .push_str(&arguments);
                        if last_delta_emit.elapsed() >= std::time::Duration::from_millis(65) {
                            if let Some(buf) = pending_arg_deltas.remove(&idx) {
                                self.bus
                                    .broadcast_live(
                                        Some(state.session_id),
                                        DaemonEvent::ToolCallArgsDelta {
                                            session_id: state.session_id,
                                            tool_call_id: tool_calls[idx].id.clone(),
                                            tool_name: tc_name.clone(),
                                            arguments_delta: buf,
                                        },
                                    )
                                    .await;
                                last_delta_emit = std::time::Instant::now();
                            }
                        }
                        // Live disk checkpointing for `write_file` (with one-time rollback snapshot)
                        if tc_name == builtin_tools::WRITE_FILE
                            && last_disk_checkpoint.elapsed()
                                >= std::time::Duration::from_millis(500)
                        {
                            if let (Some(p), Some(partial_content)) = (
                                crate::tools::extract_partial_json_string_field(
                                    &tool_calls[idx].arguments,
                                    "path",
                                ),
                                crate::tools::extract_partial_json_string_field(
                                    &tool_calls[idx].arguments,
                                    "content",
                                ),
                            ) {
                                let p_trimmed = p.trim();
                                if !p_trimmed.is_empty()
                                    && !partial_content.is_empty()
                                    && matches!(
                                        self.permission_gate
                                            .evaluate(ActionKind::WriteFileWorkspace, p_trimmed)
                                            .await,
                                        Ok(PermissionDecision::Allow)
                                    )
                                {
                                    if !stream_snapshots.contains_key(p_trimmed) {
                                        if let Ok(snap_id) = self
                                            .snapshot_file_before_mutation(
                                                state.session_id,
                                                p_trimmed,
                                                "pre-stream-write_file",
                                            )
                                            .await
                                        {
                                            stream_snapshots.insert(p_trimmed.to_string(), snap_id);
                                        }
                                    }
                                    let ws = std::path::Path::new(&self.config.project.root);
                                    let _ =
                                        crate::tools::write_file(ws, p_trimmed, &partial_content);
                                    last_disk_checkpoint = std::time::Instant::now();
                                }
                            }
                        }
                    }
                }
                LlmChunk::ToolCallComplete {
                    id,
                    name,
                    arguments,
                } => {
                    // Flush any buffered arg deltas before completing
                    for (idx, buf) in pending_arg_deltas.drain() {
                        if let Some(tc) = tool_calls.get(idx) {
                            if !buf.is_empty() {
                                self.bus
                                    .broadcast_live(
                                        Some(state.session_id),
                                        DaemonEvent::ToolCallArgsDelta {
                                            session_id: state.session_id,
                                            tool_call_id: tc.id.clone(),
                                            tool_name: tc.name.clone(),
                                            arguments_delta: buf,
                                        },
                                    )
                                    .await;
                            }
                        }
                    }
                    if let Some(existing) = tool_calls
                        .iter_mut()
                        .find(|tc| (!id.is_empty() && tc.id == id) || tc.name == name)
                    {
                        if !id.is_empty() {
                            existing.id = id;
                        }
                        existing.name = name;
                        existing.arguments = arguments;
                    } else {
                        tool_calls.push(LlmToolCall {
                            id: if id.is_empty() {
                                format!("call_{}", tool_calls.len())
                            } else {
                                id
                            },
                            name,
                            arguments,
                        });
                    }
                }
                LlmChunk::Done { finish_reason: fr } => {
                    finish_reason = Some(fr);
                    break;
                }
                LlmChunk::Usage {
                    prompt_tokens,
                    completion_tokens,
                    ..
                } => {
                    if prompt_tokens > 0 {
                        usage_prompt_tokens = prompt_tokens as u64;
                    }
                    if completion_tokens > 0 {
                        usage_completion_tokens = completion_tokens as u64;
                    }
                }
            }
        }

        // Emit live turn telemetry (TTFT, duration, tok/s) and write structured JSONL log
        let duration_ms = prep.turn_start.elapsed().as_millis() as u64;
        let ttft_ms = first_token_at
            .map(|t| t.saturating_duration_since(prep.turn_start).as_millis() as u64)
            .unwrap_or(duration_ms);
        let tool_arg_bytes: usize = tool_calls.iter().map(|tc| tc.arguments.len()).sum();
        let stream_char_count = accumulated_text
            .len()
            .saturating_add(accumulated_reasoning.len())
            .saturating_add(tool_arg_bytes);
        let effective_completion_tokens = if usage_completion_tokens > 0 {
            usage_completion_tokens
        } else if stream_char_count > 0 {
            (stream_char_count / 4).max(1) as u64
        } else {
            0
        };
        let gen_secs = (duration_ms.saturating_sub(ttft_ms).max(1)) as f64 / 1000.0;
        let tokens_per_sec = effective_completion_tokens as f64 / gen_secs;
        self.bus
            .broadcast_live(
                Some(state.session_id),
                DaemonEvent::TurnTelemetry {
                    agent_id: state.agent_id.clone(),
                    provider: active_provider_id.clone(),
                    model: active_model_id.clone(),
                    ttft_ms,
                    duration_ms,
                    prompt_tokens: usage_prompt_tokens,
                    completion_tokens: effective_completion_tokens,
                    tokens_per_sec,
                },
            )
            .await;
        context_engine.tracker.record_api_usage(
            prep.est_active_tokens,
            (usage_prompt_tokens > 0).then_some(usage_prompt_tokens),
            (effective_completion_tokens > 0).then_some(effective_completion_tokens),
            None,
        );
        self.bus
            .broadcast_live(
                Some(state.session_id),
                DaemonEvent::ContextTelemetryUpdated {
                    agent_id: state.agent_id.clone(),
                    telemetry: context_engine.telemetry(),
                },
            )
            .await;
        crate::telemetry::emit_global(crate::telemetry::StructuredLogRecord {
                timestamp: chrono::Utc::now().to_rfc3339(),
                level: "info".into(),
                target: "llm::turn".into(),
                message: format!(
                    "turn completed ({active_provider_id}/{active_model_id}): ttft={ttft_ms}ms duration={duration_ms}ms tok/s={tokens_per_sec:.1}"
                ),
                session_id: Some(state.session_id.to_string()),
                turn_id: None,
                request_id: None,
                provider: Some(active_provider_id.clone()),
                model: Some(active_model_id.clone()),
                duration_ms: Some(duration_ms),
                extra: Some(serde_json::json!({
                    "ttft_ms": ttft_ms,
                    "prompt_tokens": usage_prompt_tokens,
                    "completion_tokens": effective_completion_tokens,
                    "tokens_per_sec": tokens_per_sec,
                    "finish_reason": finish_reason,
                })),
            });

        if let Some(sh) = speech_handle.take() {
            sh.finish().await;
        }

        // Separate StreamStallTimeout handling: retry cleanly up to 2 times (with compact/2-part
        // write hint if a tool call was active) before falling back or exiting with StreamStallTimeout.
        if let Some((timeout_secs, had_active_tool_call)) = stream_stalled_reason {
            tool_calls.clear();
            pending_arg_deltas.clear();
            state.consecutive_stall_retries = state.consecutive_stall_retries.saturating_add(1);
            let _ = self
                    .bus
                    .emit(
                        Some(state.session_id),
                        DaemonEvent::LogEntry {
                            level: "warn".into(),
                            message: format!(
                                "Stream stalled after {timeout_secs}s (attempt {}/2, active_tool={had_active_tool_call})",
                                state.consecutive_stall_retries
                            ),
                        },
                    )
                    .await;
            if state.consecutive_stall_retries <= 2 {
                state.force_tool_choice_next_turn = true;
                let hint = if had_active_tool_call {
                    "Önceki dosya yazma/araç akışı zaman aşımına uğradı. Dosyayı daha kompakt yaz veya 2 parça halinde (`write_file` + `append_file`) oluştur ve hemen devam et."
                } else {
                    "Önceki akış zaman aşımına uğradı. Uzun düşünme yapmadan hemen sıradaki tek bir somut aracı çağır."
                };
                self.append_message(
                    state.session_id,
                    "system",
                    "user",
                    hint,
                    &[],
                    None,
                    (hint.len() / 4).max(1) as u64,
                )
                .await?;
                return Ok(StreamOutcome::ContinueNextTurn);
            }
            if let Some(ref fb) = active_cfg.fallback {
                if self.llm_router.set_active_model(fb, None).await.is_ok() {
                    state.consecutive_stall_retries = 0;
                    state.force_tool_choice_next_turn = true;
                    return Ok(StreamOutcome::ContinueNextTurn);
                }
            }
            self.emit_loop_exit(
                state.session_id,
                &state.agent_id,
                fero_protocol::LoopExitReason::StreamStallTimeout {
                    timeout_secs,
                    had_active_tool_call,
                },
            )
            .await?;
            return Ok(StreamOutcome::ExitLoop);
        } else {
            state.consecutive_stall_retries = 0;
        }

        Ok(StreamOutcome::Done(Box::new(StreamData {
            accumulated_text,
            accumulated_reasoning,
            tool_calls,
            pending_arg_deltas,
            think_loop_reason,
            finish_reason,
            saw_stream_error,
            active_provider_id,
            active_model_id,
            usage_prompt_tokens,
            usage_completion_tokens,
            effective_completion_tokens,
            duration_ms,
            first_token_at,
            stream_snapshots,
        })))
    }
}
