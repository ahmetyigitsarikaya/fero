use super::TransportComponents;
use crate::transport::handler::JsonRpcDispatcher;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[allow(unused_variables)]
pub(super) fn register_provider_handlers(
    dispatcher: &Arc<JsonRpcDispatcher>,
    components: &TransportComponents,
    shutdown: &CancellationToken,
) {
    {
        let llm_router = components.llm_router.clone();
        dispatcher.register("provider.list", move |_params| {
            let llm_router = llm_router.clone();
            Box::pin(async move {
                let active_provider = llm_router.active_provider_name().await;
                let active_model = llm_router.active_model_name().await;
                let think_level = llm_router.think_level().await;
                let providers = llm_router.list_models().await;
                let presets = crate::llm::builtin_presets();
                Ok(serde_json::json!({
                    "active_provider": active_provider,
                    "active_model": active_model,
                    "think_level": think_level.as_str(),
                    "providers": providers,
                    "presets": presets,
                }))
            })
        });
    }

    {
        let llm_router = components.llm_router.clone();
        let telemetry = components.telemetry.clone();
        let default_ctx = components.config.max_context_tokens;
        dispatcher.register("provider.upsert", move |params| {
            let llm_router = llm_router.clone();
            let telemetry = telemetry.clone();
            Box::pin(async move {
                let id = params
                    .get("name")
                    .or_else(|| params.get("id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'name' parameter".into())
                    })?
                    .to_string();
                let kind_str = params
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("openai_compat");
                let kind = fero_protocol::ProviderKind::parse(kind_str).ok_or_else(|| {
                    crate::error::CoreError::InvalidParams(format!(
                        "unsupported provider kind '{kind_str}'"
                    ))
                })?;
                let base_url = params
                    .get("base_url")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let model = params
                    .get("model")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "default".into());
                let api_key_env = params
                    .get("api_key_env")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let fallback = params
                    .get("fallback")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let preset = params
                    .get("preset")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let context_window = params
                    .get("context_window")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as u32);
                let supports_tools = params.get("supports_tools").and_then(|v| v.as_bool());
                let supports_thinking = params.get("supports_thinking").and_then(|v| v.as_bool());
                let extra_headers: std::collections::HashMap<String, String> = params
                    .get("extra_headers")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let models: Vec<fero_protocol::ProviderModelEntry> = params
                    .get("models")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();

                if let Some(raw_key) = params.get("api_key").and_then(|v| v.as_str()) {
                    crate::llm::save_local_secret(&id, raw_key)?;
                }

                let cfg = fero_protocol::ProviderConfig {
                    id: id.clone(),
                    kind,
                    base_url: base_url.clone(),
                    model: model.clone(),
                    models: models.clone(),
                    api_key_env: api_key_env.clone(),
                    fallback: fallback.clone(),
                    preset: preset.clone(),
                    context_window,
                    supports_tools,
                    supports_thinking,
                    extra_headers: extra_headers.clone(),
                    max_retries: 2,
                    temperature: 0.2,
                    max_tokens: context_window.unwrap_or(32_768),
                };

                let option = llm_router.upsert_provider(cfg).await?;
                let runtime_entry = fero_protocol::RuntimeProviderConfig {
                    kind: kind.as_str().to_string(),
                    base_url: base_url.unwrap_or_default(),
                    model,
                    models: option.models.clone(),
                    api_key_env,
                    fallback,
                    preset,
                    context_window,
                    supports_tools,
                    supports_thinking,
                    extra_headers,
                };
                if let Err(err) = crate::config::persist_global_provider_upsert(&id, runtime_entry)
                {
                    tracing::warn!(error = %err, "failed to persist provider upsert");
                }
                telemetry.log(
                    "info",
                    "provider::upsert",
                    format!("Upserted provider '{id}' ({})", kind.as_str()),
                    None,
                );
                let active_ctx = llm_router
                    .active_config()
                    .await
                    .context_window
                    .unwrap_or(default_ctx);
                Ok(serde_json::json!({
                    "provider": option,
                    "providers": llm_router.list_models().await,
                    "max_context_tokens": active_ctx,
                }))
            })
        });
    }

    {
        let llm_router = components.llm_router.clone();
        let telemetry = components.telemetry.clone();
        dispatcher.register("provider.delete", move |params| {
            let llm_router = llm_router.clone();
            let telemetry = telemetry.clone();
            Box::pin(async move {
                let id = params
                    .get("name")
                    .or_else(|| params.get("id"))
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'name' parameter".into())
                    })?;
                let deleted = llm_router.delete_provider(id).await?;
                let _ = crate::llm::delete_local_secret(id);
                if let Err(err) = crate::config::persist_global_provider_delete(id) {
                    tracing::warn!(error = %err, "failed to persist provider delete");
                }
                telemetry.log(
                    "info",
                    "provider::delete",
                    format!("Deleted provider '{id}' (existed={deleted})"),
                    None,
                );
                Ok(serde_json::json!({
                    "deleted": deleted,
                    "providers": llm_router.list_models().await,
                }))
            })
        });
    }

    {
        let llm_router = components.llm_router.clone();
        dispatcher.register("provider.test", move |params| {
            let llm_router = llm_router.clone();
            Box::pin(async move {
                if let Some(name) = params
                    .get("name")
                    .or_else(|| params.get("provider"))
                    .and_then(|v| v.as_str())
                {
                    let res = llm_router.test_provider(name).await?;
                    return Ok(serde_json::to_value(res)?);
                }
                Err(crate::error::CoreError::InvalidParams(
                    "missing 'name' or 'provider' parameter".into(),
                ))
            })
        });
    }

    {
        let llm_router = components.llm_router.clone();
        dispatcher.register("provider.models", move |params| {
            let llm_router = llm_router.clone();
            Box::pin(async move {
                let name = params
                    .get("name")
                    .or_else(|| params.get("provider"))
                    .and_then(|v| v.as_str());
                let target = match name {
                    Some(n) => n.to_string(),
                    None => llm_router.active_provider_name().await,
                };
                let models = llm_router.discover_provider_models(&target).await?;
                Ok(serde_json::json!({
                    "provider": target,
                    "models": models,
                }))
            })
        });
    }

    {
        let llm_router = components.llm_router.clone();
        dispatcher.register("provider.models.toggle", move |params| {
            let llm_router = llm_router.clone();
            Box::pin(async move {
                let provider = params
                    .get("provider")
                    .or_else(|| params.get("name"))
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams(
                            "missing 'provider' parameter".into(),
                        )
                    })?;
                let model_id = params
                    .get("model")
                    .or_else(|| params.get("id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'model' parameter".into())
                    })?
                    .to_string();
                let enabled = params
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let remove = params
                    .get("remove")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let display_name = params
                    .get("display_name")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let context_window = params
                    .get("context_window")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as u32);
                let max_output_tokens = params
                    .get("max_output_tokens")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as u32);
                let supports_tools = params.get("supports_tools").and_then(|v| v.as_bool());
                let supports_thinking = params.get("supports_thinking").and_then(|v| v.as_bool());
                let supported_think_levels: Vec<fero_protocol::ThinkLevel> = params
                    .get("supported_think_levels")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().and_then(fero_protocol::ThinkLevel::parse))
                            .collect()
                    })
                    .unwrap_or_default();

                let entry = fero_protocol::ProviderModelEntry {
                    id: model_id,
                    display_name,
                    enabled,
                    context_window,
                    max_output_tokens,
                    supports_tools,
                    supports_thinking,
                    supported_think_levels,
                };
                let models = llm_router
                    .toggle_provider_model(provider, entry, remove)
                    .await?;
                if let Err(err) =
                    crate::config::persist_global_provider_models(provider, models.clone())
                {
                    tracing::warn!(error = %err, "failed to persist provider models");
                }
                Ok(serde_json::json!({
                    "provider": provider,
                    "models": models,
                    "providers": llm_router.list_models().await,
                }))
            })
        });
    }

    {
        let llm_router = components.llm_router.clone();
        dispatcher.register("model.list", move |_params| {
            let llm_router = llm_router.clone();
            Box::pin(async move {
                let active_provider = llm_router.active_provider_name().await;
                let active_model = llm_router.active_model_name().await;
                let think_level = llm_router.think_level().await;
                let providers = llm_router.list_models().await;
                Ok(serde_json::json!({
                    "active_provider": active_provider,
                    "active_model": active_model,
                    "think_level": think_level.as_str(),
                    "providers": providers,
                }))
            })
        });
    }

    for method_name in ["model.set", "model.select"] {
        let llm_router = components.llm_router.clone();
        let bus = components.bus.clone();
        let telemetry = components.telemetry.clone();
        let default_ctx = components.config.max_context_tokens;
        dispatcher.register(method_name, move |params| {
                let llm_router = llm_router.clone();
                let bus = bus.clone();
                let telemetry = telemetry.clone();
                Box::pin(async move {
                    let provider =
                        params
                            .get("provider")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| {
                                crate::error::CoreError::InvalidParams(
                                    "missing 'provider' parameter".into(),
                                )
                            })?;
                    let model = params
                        .get("model")
                        .and_then(|v| v.as_str())
                        .map(String::from);
                    let (active_provider, active_model) =
                        llm_router.set_active_model(provider, model).await?;
                    if let Some(level_str) = params.get("think_level").and_then(|v| v.as_str()) {
                        if let Some(lvl) = fero_protocol::ThinkLevel::parse(level_str) {
                            llm_router.set_think_level(lvl).await;
                            let _ = crate::config::persist_global_think_level(lvl);
                        }
                    }
                    let think_level = llm_router.think_level().await;
                    if let Err(err) = crate::config::persist_global_model_selection(
                        &active_provider,
                        &active_model,
                    ) {
                        tracing::warn!(error = %err, "failed to persist global model selection");
                    }
                    let _ = bus
                        .emit(
                            None,
                            fero_protocol::DaemonEvent::ModelChanged {
                                provider: active_provider.clone(),
                                model: active_model.clone(),
                                think_level,
                            },
                        )
                        .await;
                    telemetry.log(
                        "info",
                        "model::select",
                        format!(
                            "Switched active model to {active_provider}/{active_model} (think={think_level})"
                        ),
                        None,
                    );
                    let active_ctx = llm_router
                        .active_config()
                        .await
                        .context_window
                        .unwrap_or(default_ctx);
                    Ok(serde_json::json!({
                        "active_provider": active_provider,
                        "active_model": active_model,
                        "think_level": think_level.as_str(),
                        "max_context_tokens": active_ctx,
                        "providers": llm_router.list_models().await,
                    }))
                })
            });
    }

    {
        let llm_router = components.llm_router.clone();
        let bus = components.bus.clone();
        let telemetry = components.telemetry.clone();
        dispatcher.register("thinking.set", move |params| {
            let llm_router = llm_router.clone();
            let bus = bus.clone();
            let telemetry = telemetry.clone();
            Box::pin(async move {
                let level_str = params
                    .get("level")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams(
                            "missing 'level' parameter (off|low|medium|high)".into(),
                        )
                    })?;
                let level = fero_protocol::ThinkLevel::parse(level_str).ok_or_else(|| {
                    crate::error::CoreError::InvalidParams(format!(
                        "invalid think level '{level_str}' (expected off|low|medium|high)"
                    ))
                })?;
                llm_router.set_think_level(level).await;
                let _ = crate::config::persist_global_think_level(level);
                let active_provider = llm_router.active_provider_name().await;
                let active_model = llm_router.active_model_name().await;
                let _ = bus
                    .emit(
                        None,
                        fero_protocol::DaemonEvent::ModelChanged {
                            provider: active_provider.clone(),
                            model: active_model.clone(),
                            think_level: level,
                        },
                    )
                    .await;
                telemetry.log(
                    "info",
                    "thinking::set",
                    format!("Think level set to {level}"),
                    None,
                );
                Ok(serde_json::json!({
                    "think_level": level.as_str(),
                    "active_provider": active_provider,
                    "active_model": active_model,
                }))
            })
        });
    }

    {
        let telemetry = components.telemetry.clone();
        dispatcher.register("logs.tail", move |params| {
            let telemetry = telemetry.clone();
            Box::pin(async move {
                let limit = params
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(100)
                    .clamp(1, 1000) as usize;
                let level = params.get("level").and_then(|v| v.as_str());
                let component = params.get("component").and_then(|v| v.as_str());
                let search = params.get("search").and_then(|v| v.as_str());
                let entries = telemetry.tail(limit, level, component, search);
                Ok(serde_json::json!({
                    "log_dir": telemetry.log_dir().to_string_lossy(),
                    "log_file": telemetry.current_log_file().to_string_lossy(),
                    "entries": entries,
                }))
            })
        });
    }

    {
        let telemetry = components.telemetry.clone();
        dispatcher.register("logs.export", move |params| {
            let telemetry = telemetry.clone();
            Box::pin(async move {
                let limit = params
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(500)
                    .clamp(1, 5000) as usize;
                let jsonl = telemetry.export_jsonl(limit);
                Ok(serde_json::json!({
                    "log_dir": telemetry.log_dir().to_string_lossy(),
                    "jsonl": jsonl,
                }))
            })
        });
    }

    {
        let state_path = components.config.project.daemon_file.clone();
        let shutdown = shutdown.clone();
        dispatcher.register("daemon.shutdown", move |_params| {
            let state_path = state_path.clone();
            let shutdown = shutdown.clone();
            Box::pin(async move {
                if let Ok(bytes) = tokio::fs::read(&state_path).await {
                    if let Ok(state) =
                        serde_json::from_slice::<fero_protocol::DaemonStateFile>(&bytes)
                    {
                        if state.pid == std::process::id() {
                            tokio::fs::remove_file(&state_path).await.ok();
                        }
                    }
                }
                shutdown.cancel();
                Ok(serde_json::json!({ "shutting_down": true }))
            })
        });
    }
}
