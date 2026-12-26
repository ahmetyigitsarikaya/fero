//! ProviderRouter: live provider/model hot-switching, ThinkLevel management,
//! Retry-After backoff, and automatic failover to configured fallback providers.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use fero_protocol::{
    ProviderConfig, ProviderKind, ProviderModelEntry, ThinkLevel, WorkspaceConfig,
};
use futures_util::Stream;
use tokio::sync::RwLock;
use tokio::time::sleep;

use super::anthropic::AnthropicProvider;
use super::catalog::{
    discover_models, has_api_key_configured, infer_model_metadata, test_provider_connection,
};
use super::gemini::GeminiProvider;
use super::mock::MockLlmProvider;
use super::openai_compat::OpenAiCompatProvider;
use super::types::{
    DiscoveredModel, LlmChunk, LlmProvider, LlmRequest, ModelOption, ProviderTestResult,
};
use crate::error::{CoreError, Result};
use crate::telemetry::redact_secrets;

#[derive(Clone)]
struct RouterState {
    configs: Vec<ProviderConfig>,
    providers: Vec<Arc<dyn LlmProvider>>,
    active_index: usize,
    think_level: ThinkLevel,
}

/// Manages configured LLM providers, live model/think switching, retries, and fallback failover.
#[derive(Clone)]
pub struct ProviderRouter {
    inner: Arc<RwLock<RouterState>>,
}

impl ProviderRouter {
    pub fn build_provider(cfg: &ProviderConfig) -> Result<Arc<dyn LlmProvider>> {
        match cfg.kind {
            ProviderKind::Mock => Ok(Arc::new(MockLlmProvider::new())),
            ProviderKind::OpenAiCompat => Ok(Arc::new(OpenAiCompatProvider::new(cfg.clone())?)),
            ProviderKind::Anthropic => Ok(Arc::new(AnthropicProvider::new(cfg.clone())?)),
            ProviderKind::Gemini => Ok(Arc::new(GeminiProvider::new(cfg.clone())?)),
        }
    }

    pub fn new(config: &WorkspaceConfig) -> Result<Self> {
        let mut configs: Vec<ProviderConfig> = if config.providers.is_empty() {
            vec![ProviderConfig::mock()]
        } else {
            config.providers.clone()
        };

        let active_index = config
            .active_provider
            .as_deref()
            .and_then(|id| configs.iter().position(|p| p.id == id))
            .unwrap_or(0);

        let mut providers: Vec<Arc<dyn LlmProvider>> = Vec::with_capacity(configs.len());
        for p in &configs {
            providers.push(Self::build_provider(p)?);
        }

        if configs.is_empty() {
            let mock = ProviderConfig::mock();
            providers.push(Arc::new(MockLlmProvider::new()));
            configs.push(mock);
        }

        Ok(Self {
            inner: Arc::new(RwLock::new(RouterState {
                configs,
                providers,
                active_index,
                think_level: config.think_level,
            })),
        })
    }

    /// Construct a router backed by an explicit provider (used in unit/integration tests).
    pub fn from_single(provider: Arc<dyn LlmProvider>, config: ProviderConfig) -> Self {
        Self {
            inner: Arc::new(RwLock::new(RouterState {
                configs: vec![config],
                providers: vec![provider],
                active_index: 0,
                think_level: ThinkLevel::Off,
            })),
        }
    }

    /// Shorthand constructor for tests wrapping a single `Arc<dyn LlmProvider>`.
    pub fn with_provider(provider: Arc<dyn LlmProvider>) -> Self {
        let mut cfg = ProviderConfig::mock();
        cfg.id = provider.name().to_string();
        Self::from_single(provider, cfg)
    }

    pub async fn active_provider_name(&self) -> String {
        let guard = self.inner.read().await;
        guard
            .configs
            .get(guard.active_index)
            .map(|c| c.id.clone())
            .unwrap_or_else(|| "mock".into())
    }

    pub async fn active_model_name(&self) -> String {
        let guard = self.inner.read().await;
        guard
            .configs
            .get(guard.active_index)
            .map(|c| c.model.clone())
            .unwrap_or_else(|| "mock-echo-1".into())
    }

    pub async fn think_level(&self) -> ThinkLevel {
        self.inner.read().await.think_level
    }

    pub async fn set_think_level(&self, level: ThinkLevel) -> ThinkLevel {
        let mut guard = self.inner.write().await;
        guard.think_level = level;
        level
    }

    pub async fn active_config(&self) -> ProviderConfig {
        let guard = self.inner.read().await;
        guard
            .configs
            .get(guard.active_index)
            .cloned()
            .unwrap_or_else(ProviderConfig::mock)
    }

    pub async fn get_provider_config(&self, id: &str) -> Option<ProviderConfig> {
        let guard = self.inner.read().await;
        guard.configs.iter().find(|c| c.id == id).cloned()
    }

    pub async fn active_context_window(&self) -> u32 {
        let cfg = self.active_config().await;
        Self::build_model_option(&cfg, true)
            .context_window
            .unwrap_or(32_768)
    }

    fn build_model_option(c: &ProviderConfig, active: bool) -> ModelOption {
        let inferred = infer_model_metadata(c.kind, c.preset.as_deref(), &c.model);
        let active_entry = c.models.iter().find(|m| m.id == c.model);
        let context_window = active_entry
            .and_then(|m| m.context_window)
            .or(c.context_window)
            .or(Some(inferred.context_window));
        let max_output_tokens = active_entry
            .and_then(|m| m.max_output_tokens)
            .or(Some(inferred.max_output_tokens));
        let supports_tools = active_entry
            .and_then(|m| m.supports_tools)
            .or(c.supports_tools)
            .or(Some(inferred.supports_tools));
        let supports_thinking = active_entry
            .and_then(|m| m.supports_thinking)
            .or(c.supports_thinking)
            .or(Some(inferred.supports_thinking));
        let supported_think_levels = if supports_thinking == Some(false) {
            Vec::new()
        } else if let Some(entry) = active_entry.filter(|e| !e.supported_think_levels.is_empty()) {
            entry.supported_think_levels.clone()
        } else {
            inferred.supported_think_levels
        };

        let mut models = c.models.clone();
        if !c.model.trim().is_empty() && !models.iter().any(|m| m.id == c.model) {
            models.insert(
                0,
                ProviderModelEntry {
                    id: c.model.clone(),
                    display_name: None,
                    enabled: true,
                    context_window,
                    max_output_tokens,
                    supports_tools,
                    supports_thinking,
                    supported_think_levels: supported_think_levels.clone(),
                },
            );
        }

        ModelOption {
            id: c.id.clone(),
            provider: c.id.clone(),
            kind: c.kind.as_str().to_string(),
            model: c.model.clone(),
            base_url: c.base_url.clone(),
            is_active: active,
            active,
            preset: c.preset.clone(),
            api_key_env: c.api_key_env.clone(),
            has_api_key: has_api_key_configured(c),
            fallback: c.fallback.clone(),
            context_window,
            max_output_tokens,
            supports_tools,
            supports_thinking,
            supported_think_levels,
            models,
        }
    }

    pub async fn list_models(&self) -> Vec<ModelOption> {
        let guard = self.inner.read().await;
        guard
            .configs
            .iter()
            .enumerate()
            .map(|(idx, c)| Self::build_model_option(c, idx == guard.active_index))
            .collect()
    }

    /// Expanded list with one `ModelOption` per enabled model across all configured providers.
    /// Used by Swarm `ModelPool` and routing so every enabled model can be selected/routed independently.
    pub async fn list_enabled_model_entries(&self) -> Vec<ModelOption> {
        let guard = self.inner.read().await;
        let mut out = Vec::new();
        for (idx, c) in guard.configs.iter().enumerate() {
            let provider_active = idx == guard.active_index;
            let base = Self::build_model_option(c, provider_active);
            let enabled_entries: Vec<ProviderModelEntry> =
                base.models.iter().filter(|m| m.enabled).cloned().collect();
            if enabled_entries.is_empty() {
                out.push(base);
                continue;
            }
            for entry in enabled_entries {
                let mut item = base.clone();
                let is_entry_active = provider_active && entry.id == c.model;
                item.model = entry.id.clone();
                item.is_active = is_entry_active;
                item.active = is_entry_active;
                item.context_window = entry.context_window.or(base.context_window);
                item.max_output_tokens = entry.max_output_tokens.or(base.max_output_tokens);
                item.supports_tools = entry.supports_tools.or(base.supports_tools);
                item.supports_thinking = entry.supports_thinking.or(base.supports_thinking);
                item.supported_think_levels = if item.supports_thinking == Some(false) {
                    Vec::new()
                } else if !entry.supported_think_levels.is_empty() {
                    entry.supported_think_levels.clone()
                } else {
                    base.supported_think_levels.clone()
                };
                item.models = vec![entry];
                out.push(item);
            }
        }
        out
    }

    /// Add or update a provider live without restarting the daemon.
    pub async fn upsert_provider(&self, mut cfg: ProviderConfig) -> Result<ModelOption> {
        if !cfg.model.trim().is_empty() && !cfg.models.iter().any(|m| m.id == cfg.model) {
            let meta = infer_model_metadata(cfg.kind, cfg.preset.as_deref(), &cfg.model);
            cfg.models.insert(
                0,
                ProviderModelEntry {
                    id: cfg.model.clone(),
                    display_name: None,
                    enabled: true,
                    context_window: cfg.context_window.or(Some(meta.context_window)),
                    max_output_tokens: Some(meta.max_output_tokens),
                    supports_tools: cfg.supports_tools.or(Some(meta.supports_tools)),
                    supports_thinking: cfg.supports_thinking.or(Some(meta.supports_thinking)),
                    supported_think_levels: if cfg.supports_thinking == Some(false) {
                        Vec::new()
                    } else {
                        meta.supported_think_levels
                    },
                },
            );
        }
        let built = Self::build_provider(&cfg)?;
        let mut guard = self.inner.write().await;
        let idx = if let Some(pos) = guard.configs.iter().position(|c| c.id == cfg.id) {
            if cfg.models.is_empty() && !guard.configs[pos].models.is_empty() {
                cfg.models = guard.configs[pos].models.clone();
            }
            guard.configs[pos] = cfg.clone();
            guard.providers[pos] = built;
            pos
        } else {
            guard.configs.push(cfg.clone());
            guard.providers.push(built);
            guard.configs.len() - 1
        };
        let active = idx == guard.active_index;
        Ok(Self::build_model_option(&cfg, active))
    }

    /// Add, enable/disable, or remove a model entry inside a provider's multi-model list.
    pub async fn toggle_provider_model(
        &self,
        provider_id: &str,
        entry: ProviderModelEntry,
        remove: bool,
    ) -> Result<Vec<ProviderModelEntry>> {
        let mut guard = self.inner.write().await;
        let pos = guard
            .configs
            .iter()
            .position(|c| c.id == provider_id)
            .ok_or_else(|| CoreError::InvalidParams(format!("unknown provider '{provider_id}'")))?;
        let cfg = &mut guard.configs[pos];

        if remove {
            cfg.models.retain(|m| m.id != entry.id);
        } else if let Some(existing) = cfg.models.iter_mut().find(|m| m.id == entry.id) {
            existing.enabled = entry.enabled;
            if entry.display_name.is_some() {
                existing.display_name = entry.display_name;
            }
            if entry.context_window.is_some() {
                existing.context_window = entry.context_window;
            }
            if entry.max_output_tokens.is_some() {
                existing.max_output_tokens = entry.max_output_tokens;
            }
            if entry.supports_tools.is_some() {
                existing.supports_tools = entry.supports_tools;
            }
            if entry.supports_thinking.is_some() {
                existing.supports_thinking = entry.supports_thinking;
            }
            if !entry.supported_think_levels.is_empty() {
                existing.supported_think_levels = entry.supported_think_levels;
            }
        } else {
            let meta = infer_model_metadata(cfg.kind, cfg.preset.as_deref(), &entry.id);
            let mut normalized = entry;
            if normalized.context_window.is_none() {
                normalized.context_window = Some(meta.context_window);
            }
            if normalized.max_output_tokens.is_none() {
                normalized.max_output_tokens = Some(meta.max_output_tokens);
            }
            if normalized.supports_tools.is_none() {
                normalized.supports_tools = Some(meta.supports_tools);
            }
            if normalized.supports_thinking.is_none() {
                normalized.supports_thinking = Some(meta.supports_thinking);
            }
            if normalized.supported_think_levels.is_empty()
                && normalized.supports_thinking != Some(false)
            {
                normalized.supported_think_levels = meta.supported_think_levels;
            }
            cfg.models.push(normalized);
        }
        Ok(cfg.models.clone())
    }

    /// Delete a provider live. Refuses to delete the last remaining provider.
    pub async fn delete_provider(&self, id: &str) -> Result<bool> {
        let mut guard = self.inner.write().await;
        if guard.configs.len() <= 1 {
            return Err(CoreError::InvalidParams(
                "cannot delete the only configured provider".into(),
            ));
        }
        let Some(pos) = guard.configs.iter().position(|c| c.id == id) else {
            return Ok(false);
        };
        guard.configs.remove(pos);
        guard.providers.remove(pos);
        if guard.active_index >= guard.configs.len() {
            guard.active_index = 0;
        }
        Ok(true)
    }

    /// Hot-switch active provider and optional model override (and optional think level).
    pub async fn set_active_model(
        &self,
        provider_id: &str,
        model_override: Option<String>,
    ) -> Result<(String, String)> {
        let mut guard = self.inner.write().await;
        let idx = if let Some(pos) = guard.configs.iter().position(|c| c.id == provider_id) {
            pos
        } else if provider_id == "mock" {
            let mock_cfg = ProviderConfig::mock();
            guard.configs.push(mock_cfg);
            guard.providers.push(Arc::new(MockLlmProvider::new()));
            guard.configs.len() - 1
        } else {
            return Err(CoreError::InvalidParams(format!(
                "unknown provider '{provider_id}'"
            )));
        };

        if let Some(m) = model_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(cfg) = guard.configs.get_mut(idx) {
                cfg.model = m.to_string();
                let meta = infer_model_metadata(cfg.kind, cfg.preset.as_deref(), m);
                if let Some(entry) = cfg.models.iter_mut().find(|e| e.id == m) {
                    entry.enabled = true;
                    cfg.context_window = entry.context_window.or(Some(meta.context_window));
                    cfg.supports_thinking =
                        entry.supports_thinking.or(Some(meta.supports_thinking));
                    cfg.supports_tools = entry.supports_tools.or(Some(meta.supports_tools));
                    if let Some(out) = entry.max_output_tokens {
                        cfg.max_tokens = out;
                    }
                } else {
                    cfg.context_window = Some(meta.context_window);
                    cfg.supports_thinking = Some(meta.supports_thinking);
                    cfg.supports_tools = Some(meta.supports_tools);
                    cfg.max_tokens = meta.max_output_tokens;
                    cfg.models.push(ProviderModelEntry {
                        id: m.to_string(),
                        display_name: None,
                        enabled: true,
                        context_window: Some(meta.context_window),
                        max_output_tokens: Some(meta.max_output_tokens),
                        supports_tools: Some(meta.supports_tools),
                        supports_thinking: Some(meta.supports_thinking),
                        supported_think_levels: meta.supported_think_levels,
                    });
                }
                let rebuilt = Self::build_provider(cfg)?;
                if let Some(slot) = guard.providers.get_mut(idx) {
                    *slot = rebuilt;
                }
            }
        }

        guard.active_index = idx;
        let active = guard
            .configs
            .get(idx)
            .cloned()
            .unwrap_or_else(ProviderConfig::mock);
        Ok((active.id, active.model))
    }

    /// Test connectivity against a configured provider by ID or an ad-hoc config.
    pub async fn test_provider(&self, provider_id: &str) -> Result<ProviderTestResult> {
        let cfg = self
            .get_provider_config(provider_id)
            .await
            .ok_or_else(|| CoreError::InvalidParams(format!("unknown provider '{provider_id}'")))?;
        Ok(test_provider_connection(&cfg).await)
    }

    /// Live-discover models for a configured provider by ID.
    pub async fn discover_provider_models(
        &self,
        provider_id: &str,
    ) -> Result<Vec<DiscoveredModel>> {
        let cfg = self
            .get_provider_config(provider_id)
            .await
            .ok_or_else(|| CoreError::InvalidParams(format!("unknown provider '{provider_id}'")))?;
        discover_models(&cfg).await
    }

    /// Pick a fallback `(provider_id, model_id)` candidate excluding `(exclude_provider, exclude_model)`.
    /// Prefers an explicitly configured `fallback` provider first, then any other enabled model
    /// across configured providers (optionally preferring non-vision models when downgrading from vision errors).
    pub async fn pick_fallback_candidate(
        &self,
        exclude_provider: &str,
        exclude_model: &str,
        prefer_non_vision: bool,
    ) -> Option<(String, String)> {
        let active = self.active_config().await;
        if let Some(ref fb_id) = active.fallback {
            if let Some(fb_cfg) = self.get_provider_config(fb_id).await {
                if fb_cfg.id != exclude_provider || fb_cfg.model != exclude_model {
                    return Some((fb_cfg.id, fb_cfg.model));
                }
            }
        }

        let entries = self.list_enabled_model_entries().await;
        let candidates: Vec<_> = entries
            .into_iter()
            .filter(|m| {
                m.kind != "mock" && (m.provider != exclude_provider || m.model != exclude_model)
            })
            .collect();

        if prefer_non_vision {
            if let Some(text_first) = candidates.iter().find(|m| {
                let kind = match m.kind.as_str() {
                    "anthropic" => ProviderKind::Anthropic,
                    "gemini" => ProviderKind::Gemini,
                    "mock" => ProviderKind::Mock,
                    _ => ProviderKind::OpenAiCompat,
                };
                !super::catalog::model_supports_vision(kind, &m.model)
            }) {
                return Some((text_first.provider.clone(), text_first.model.clone()));
            }
        }

        candidates.into_iter().next().map(|m| (m.provider, m.model))
    }

    /// Complete with retries (honoring `Retry-After`) and automatic failover to `fallback`.
    pub async fn complete_stream(
        &self,
        mut request: LlmRequest,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<LlmChunk>> + Send>>> {
        let (chain, active_think) = {
            let guard = self.inner.read().await;
            let mut chain: Vec<(ProviderConfig, Arc<dyn LlmProvider>)> = Vec::new();
            if let (Some(cfg), Some(prov)) = (
                guard.configs.get(guard.active_index),
                guard.providers.get(guard.active_index),
            ) {
                chain.push((cfg.clone(), prov.clone()));
                // Follow fallback chain (up to 3 hops, avoiding cycles)
                let mut seen = vec![cfg.id.clone()];
                let mut next_fb = cfg.fallback.clone();
                while let Some(fb_id) = next_fb {
                    if seen.contains(&fb_id) || chain.len() >= 4 {
                        break;
                    }
                    seen.push(fb_id.clone());
                    if let Some(pos) = guard.configs.iter().position(|c| c.id == fb_id) {
                        if let (Some(fb_cfg), Some(fb_prov)) =
                            (guard.configs.get(pos), guard.providers.get(pos))
                        {
                            next_fb = fb_cfg.fallback.clone();
                            chain.push((fb_cfg.clone(), fb_prov.clone()));
                        } else {
                            break;
                        }
                    } else {
                        break;
                    }
                }
            }
            (chain, guard.think_level)
        };

        if request.think_level == ThinkLevel::Off {
            request.think_level = active_think;
        }

        let mut last_err: Option<CoreError> = None;

        for (hop_idx, (cfg, provider)) in chain.into_iter().enumerate() {
            let mut hop_req = request.clone();
            if hop_idx > 0 {
                // Switch model to the fallback provider's configured model
                hop_req.model = cfg.model.clone();
                if !super::catalog::model_supports_vision(cfg.kind, &cfg.model) {
                    for msg in &mut hop_req.messages {
                        if !msg.images.is_empty() {
                            msg.images.clear();
                            let note = "[Ekran görüntüsü çıkarıldı: fallback model görsel desteklemiyor, metin modunda devam ediliyor.]";
                            match msg.content.as_mut() {
                                Some(c) if !c.is_empty() => {
                                    c.push('\n');
                                    c.push_str(note);
                                }
                                _ => msg.content = Some(note.to_string()),
                            }
                        }
                    }
                }
                tracing::warn!(
                    fallback_provider = %cfg.id,
                    fallback_model = %cfg.model,
                    "failing over to fallback LLM provider"
                );
            }

            let max_attempts = cfg.max_retries.saturating_add(1).max(1);
            for attempt in 0..max_attempts {
                match provider.complete_stream(hop_req.clone()).await {
                    Ok(stream) => return Ok(stream),
                    Err(e) => {
                        let msg = e.to_string();
                        let retryable = is_retryable_error(&msg);
                        last_err = Some(e);

                        if !retryable || attempt + 1 >= max_attempts {
                            break;
                        }

                        let delay = parse_retry_after(&msg).unwrap_or_else(|| {
                            Duration::from_millis(250 * (1u64 << attempt.min(5)))
                        });
                        tracing::warn!(
                            provider = %cfg.id,
                            attempt = attempt + 1,
                            delay_ms = delay.as_millis() as u64,
                            error = %redact_secrets(&msg),
                            "transient LLM error, retrying"
                        );
                        sleep(delay).await;
                    }
                }
            }
        }

        Err(last_err.unwrap_or_else(|| CoreError::LlmProvider("no LLM providers available".into())))
    }

    /// Dispatch a single streaming completion directly to a specific `(provider_id, model)`
    /// without mutating the session's active global provider/model (used by Swarm v2).
    pub async fn complete_stream_for(
        &self,
        provider_id: &str,
        model_override: Option<&str>,
        mut request: LlmRequest,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<LlmChunk>> + Send>>> {
        let (cfg, provider) = {
            let guard = self.inner.read().await;
            let pos = guard
                .configs
                .iter()
                .position(|c| c.id.eq_ignore_ascii_case(provider_id))
                .ok_or_else(|| {
                    CoreError::LlmProvider(format!("unknown provider '{provider_id}'"))
                })?;
            let cfg = guard
                .configs
                .get(pos)
                .cloned()
                .ok_or(CoreError::NoProvider)?;
            let prov = guard
                .providers
                .get(pos)
                .cloned()
                .ok_or(CoreError::NoProvider)?;
            (cfg, prov)
        };

        if let Some(m) = model_override.map(str::trim).filter(|s| !s.is_empty()) {
            request.model = m.to_string();
        } else if request.model.trim().is_empty() {
            request.model = cfg.model;
        }
        provider.complete_stream(request).await
    }
}

fn is_retryable_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("http 408")
        || lower.contains("http 429")
        || lower.contains("http 500")
        || lower.contains("http 502")
        || lower.contains("http 503")
        || lower.contains("http 529")
        || lower.contains("overloaded")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("connection reset")
        || lower.contains("connection refused")
        || lower.contains("http request failed")
}

fn parse_retry_after(msg: &str) -> Option<Duration> {
    let marker = "[retry-after=";
    let start = msg.find(marker)? + marker.len();
    let end = msg[start..].find(']')?;
    let raw = msg[start..start + end].trim();
    let secs: u64 = raw.parse().ok()?;
    Some(Duration::from_secs(secs.clamp(1, 30)))
}
