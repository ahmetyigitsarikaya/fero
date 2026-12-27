use super::TransportComponents;
use crate::transport::handler::JsonRpcDispatcher;
use std::sync::Arc;

#[allow(unused_variables)]
pub(super) fn register_voice_interaction_handlers(
    dispatcher: &Arc<JsonRpcDispatcher>,
    components: &TransportComponents,
) {
    {
        let vm = components.voice_manager.clone();
        dispatcher.register("voice.status", move |_params| {
            let vm = vm.clone();
            Box::pin(async move {
                let st = vm.status().await;
                Ok(serde_json::to_value(st)?)
            })
        });
    }
    {
        let vm = components.voice_manager.clone();
        let storage = components.storage.clone();
        dispatcher.register("voice.transcribe", move |params| {
            let vm = vm.clone();
            let storage = storage.clone();
            Box::pin(async move {
                let b64 = params
                    .get("audio_base64")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'audio_base64'".into())
                    })?;
                let bytes = crate::voice::decode_base64(b64).map_err(|e| {
                    crate::error::CoreError::InvalidParams(format!("invalid base64: {e}"))
                })?;
                let mime_type = params
                    .get("mime_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("audio/wav")
                    .to_string();
                let filename = params
                    .get("filename")
                    .and_then(|v| v.as_str())
                    .unwrap_or("speech.wav")
                    .to_string();
                let session_id = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| uuid::Uuid::parse_str(s).ok());
                let explicit_hint = params
                    .get("context_hint")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let derived_hint = if explicit_hint.is_some() {
                    explicit_hint
                } else if let Some(sid) = session_id {
                    storage
                        .get_active_messages(sid)
                        .await
                        .ok()
                        .map(|rows| {
                            rows.iter()
                                .rev()
                                .take(2)
                                .filter_map(|r| r["content"].as_str())
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .map(|joined| joined.chars().take(180).collect::<String>())
                        .filter(|s| !s.trim().is_empty())
                } else {
                    None
                };
                let transcript = vm
                    .transcribe_with_context(
                        crate::voice::traits::AudioPayload {
                            bytes,
                            mime_type,
                            filename,
                        },
                        session_id,
                        derived_hint.as_deref(),
                    )
                    .await?;
                Ok(serde_json::json!({
                    "text": transcript.text,
                    "language": transcript.language,
                    "duration_ms": transcript.duration_ms,
                    "ignored": transcript.ignored,
                    "ignore_reason": transcript.ignore_reason,
                }))
            })
        });
    }
    {
        let vm = components.voice_manager.clone();
        dispatcher.register("voice.speak", move |params| {
            let vm = vm.clone();
            Box::pin(async move {
                let sid = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| uuid::Uuid::parse_str(s).ok())
                    .unwrap_or_else(uuid::Uuid::new_v4);
                let text = params.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let turn_id = uuid::Uuid::new_v4().to_string();
                let count = vm.speak_text_once(sid, &turn_id, text).await?;
                Ok(serde_json::json!({ "sentence_count": count, "turn_id": turn_id }))
            })
        });
    }
    {
        let vm = components.voice_manager.clone();
        dispatcher.register("voice.cancel", move |params| {
            let vm = vm.clone();
            Box::pin(async move {
                let sid = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| uuid::Uuid::parse_str(s).ok());
                let reason = params
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("user_barge_in");
                vm.cancel_playback(sid, reason).await;
                Ok(serde_json::json!({ "ok": true }))
            })
        });
    }
    {
        let vm = components.voice_manager.clone();
        let sm = components.state_machine.clone();
        let im = components.interaction_manager.clone();
        dispatcher.register("voice.interrupt", move |params| {
            let vm = vm.clone();
            let sm = sm.clone();
            let im = im.clone();
            Box::pin(async move {
                let sid = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| uuid::Uuid::parse_str(s).ok())
                    .unwrap_or_else(uuid::Uuid::new_v4);
                let reason = params
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("voice_barge_in");
                let stop_only = params
                    .get("stop_only")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                vm.interrupt(sid, reason, stop_only).await;
                im.emergency_stop(fero_protocol::EmergencyTakeoverReason::VoiceInterrupt)
                    .await;
                let cancelled_run = sm.cancel_session(sid).await;
                Ok(serde_json::json!({ "ok": true, "cancelled_run": cancelled_run }))
            })
        });
    }
    {
        let vm = components.voice_manager.clone();
        dispatcher.register("voice.test", move |params| {
            let vm = vm.clone();
            Box::pin(async move {
                let kind = params.get("kind").and_then(|v| v.as_str()).unwrap_or("tts");
                if kind == "stt" {
                    vm.test_stt().await
                } else {
                    let sample = params.get("text").and_then(|v| v.as_str());
                    vm.test_tts(sample).await
                }
            })
        });
    }

    // FeroInteraction (Hybrid Desktop Control + HUD + Overlay) RPCs
    {
        let im = components.interaction_manager.clone();
        dispatcher.register("interaction.status", move |_params| {
            let im = im.clone();
            Box::pin(async move {
                let st = im.status().await;
                Ok(serde_json::to_value(st)?)
            })
        });
    }
    {
        let im = components.interaction_manager.clone();
        dispatcher.register("interaction.set_mode", move |params| {
            let im = im.clone();
            Box::pin(async move {
                let mode_val = params
                    .get("mode")
                    .cloned()
                    .unwrap_or(serde_json::json!("guide"));
                let mode: fero_protocol::InteractionMode = serde_json::from_value(mode_val)
                    .map_err(|e| {
                        crate::error::CoreError::InvalidParams(format!(
                            "invalid interaction mode: {e}"
                        ))
                    })?;
                let st = im.set_mode(mode).await;
                Ok(serde_json::to_value(st)?)
            })
        });
    }
    {
        let im = components.interaction_manager.clone();
        dispatcher.register("interaction.stop", move |_params| {
            let im = im.clone();
            Box::pin(async move {
                im.emergency_stop(fero_protocol::EmergencyTakeoverReason::HudStop)
                    .await;
                let st = im.status().await;
                Ok(serde_json::to_value(st)?)
            })
        });
    }
    {
        let im = components.interaction_manager.clone();
        dispatcher.register("interaction.resume", move |_params| {
            let im = im.clone();
            Box::pin(async move {
                let st = im.resume().await;
                Ok(serde_json::to_value(st)?)
            })
        });
    }
    {
        let im = components.interaction_manager.clone();
        dispatcher.register("interaction.confirm", move |params| {
            let im = im.clone();
            Box::pin(async move {
                let action_id = params
                    .get("action_id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'action_id'".into())
                    })?;
                let approved = params
                    .get("approved")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let resolved = im.confirm_action(action_id, approved).await;
                Ok(serde_json::json!({ "resolved": resolved }))
            })
        });
    }
    {
        let im = components.interaction_manager.clone();
        dispatcher.register("interaction.clear_annotations", move |_params| {
            let im = im.clone();
            Box::pin(async move {
                im.clear_annotations(None).await;
                Ok(serde_json::json!({ "ok": true }))
            })
        });
    }
    {
        let im = components.interaction_manager.clone();
        dispatcher.register(
            fero_protocol::methods::INTERACTION_RELEASE_AGENT,
            move |params| {
                let im = im.clone();
                Box::pin(async move {
                    let agent_id =
                        params
                            .get("agent_id")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| {
                                crate::error::CoreError::InvalidParams("missing 'agent_id'".into())
                            })?;
                    im.release_agent(agent_id).await;
                    Ok(serde_json::json!({ "ok": true, "agent_id": agent_id }))
                })
            },
        );
    }
    {
        let bus = components.bus.clone();
        dispatcher.register(fero_protocol::methods::VOICE_SET_MIC_OWNER, move |params| {
            let bus = bus.clone();
            Box::pin(async move {
                let owner_window = params
                    .get("owner_window")
                    .and_then(|v| v.as_str())
                    .unwrap_or("main")
                    .to_string();
                bus.emit(
                    None,
                    fero_protocol::DaemonEvent::VoiceMicFocusChanged {
                        owner_window: owner_window.clone(),
                    },
                )
                .await?;
                Ok(serde_json::json!({ "ok": true, "owner_window": owner_window }))
            })
        });
    }
}
