//! Live Opt-In `ModelPool` with 3-state thread-safe Circuit Breaker (`Closed`, `Open`, `HalfOpen`)
//! and strict enforcement of `SwarmConfig::multi_provider_routing`.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use fero_protocol::{CostTier, SwarmConfig};
use serde::{Deserialize, Serialize};

use crate::llm::ModelOption;

/// Failure classification driving circuit breaker cooldowns & failover policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    RateLimit,
    Auth,
    ServerError,
    Network,
    Timeout,
    ToolLoop,
    Other,
}

impl FailureKind {
    pub fn classify(err_msg: &str) -> Self {
        let lower = err_msg.to_ascii_lowercase();
        if lower.contains("429") || lower.contains("rate limit") {
            Self::RateLimit
        } else if lower.contains("401")
            || lower.contains("403")
            || lower.contains("unauthorized")
            || lower.contains("missing api key")
        {
            Self::Auth
        } else if lower.contains("500")
            || lower.contains("502")
            || lower.contains("503")
            || lower.contains("529")
            || lower.contains("overloaded")
        {
            Self::ServerError
        } else if lower.contains("timed out") || lower.contains("timeout") {
            Self::Timeout
        } else if lower.contains("connection")
            || lower.contains("http request failed")
            || lower.contains("stream")
        {
            Self::Network
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone)]
enum BreakerState {
    Closed {
        consecutive_failures: u32,
    },
    Open {
        until: Instant,
        reason: String,
        failure_kind: FailureKind,
        trip_count: u32,
    },
    HalfOpen {
        trip_count: u32,
    },
}

impl Default for BreakerState {
    fn default() -> Self {
        Self::Closed {
            consecutive_failures: 0,
        }
    }
}

/// Snapshot of a single pool entry returned by `swarm.model_pool`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelPoolEntry {
    pub provider: String,
    pub model: String,
    pub dialect: String,
    pub context_window: u32,
    pub supports_tools: bool,
    pub supports_thinking: bool,
    pub cost_tier: CostTier,
    pub tags: Vec<String>,
    pub configured: bool,
    pub circuit_state: String,
    pub cooldown_remaining_sec: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failure_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Result of `ModelPool::resolve_route`.
#[derive(Debug, Clone)]
pub struct ResolvedRoute {
    pub provider: String,
    pub model: String,
    /// Set when a requested provider was clamped (e.g. `multi_provider_routing = false` or allowlist).
    pub clamped_notice: Option<String>,
}

/// Thread-safe live model pool & circuit breaker (uses `std::sync::RwLock`, never held across `.await`).
#[derive(Clone, Default)]
pub struct ModelPool {
    breakers: Arc<RwLock<HashMap<(String, String), BreakerState>>>,
}

/// Input parameters for `ModelPool::resolve_route`.
pub struct RouteRequest<'a> {
    pub swarm_cfg: &'a SwarmConfig,
    pub options: &'a [ModelOption],
    pub primary_provider: &'a str,
    pub primary_model: &'a str,
    pub requested_provider: Option<&'a str>,
    pub requested_model: Option<&'a str>,
    pub fallback_specs: &'a [String],
}

impl ModelPool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Infer cost tier and capability tags from provider/model metadata.
    pub fn infer_cost_and_tags(opt: &ModelOption) -> (CostTier, Vec<String>) {
        let mut tags = Vec::new();
        let prov_l = opt.provider.to_ascii_lowercase();
        let model_l = opt.model.to_ascii_lowercase();
        let is_local = opt
            .base_url
            .as_deref()
            .map(crate::llm::is_local_endpoint)
            .unwrap_or(false)
            || opt.kind == "mock";

        let cost_tier = if is_local || prov_l.contains("local") || prov_l.contains("ollama") {
            tags.push("local".into());
            CostTier::Free
        } else if model_l.contains("haiku")
            || model_l.contains("mini")
            || model_l.contains("flash")
            || model_l.contains("8b")
            || model_l.contains("7b")
        {
            tags.push("fast".into());
            CostTier::Low
        } else if model_l.contains("opus") || model_l.contains("o1") || model_l.contains("o3") {
            CostTier::High
        } else {
            CostTier::Mid
        };

        if model_l.contains("sonnet")
            || model_l.contains("coder")
            || model_l.contains("gpt-4")
            || model_l.contains("gpt-5")
            || model_l.contains("deepseek")
            || model_l.contains("qwen")
        {
            tags.push("coding".into());
        }
        if model_l.contains("sonnet") || model_l.contains("gemini") || model_l.contains("gpt-4o") {
            tags.push("frontend".into());
        }
        if opt.supports_thinking.unwrap_or(false)
            || model_l.contains("reasoner")
            || model_l.contains("r1")
            || model_l.contains("thinking")
        {
            tags.push("reasoning".into());
            tags.push("review".into());
        }
        if tags.is_empty() {
            tags.push("general".into());
        }
        (cost_tier, tags)
    }

    /// Record a successful call, closing the circuit breaker.
    pub fn record_success(&self, provider: &str, model: &str) {
        if let Ok(mut guard) = self.breakers.write() {
            guard.insert(
                (provider.to_string(), model.to_string()),
                BreakerState::Closed {
                    consecutive_failures: 0,
                },
            );
        }
    }

    /// Manually reset circuit-breaker cooldowns for `provider` (all models or one specific `model`)
    /// back to `Closed` (healthy). Returns the number of entries reset.
    pub fn reset_breaker(&self, provider: &str, model: Option<&str>) -> usize {
        let mut count = 0usize;
        if let Ok(mut guard) = self.breakers.write() {
            if let Some(m) = model.filter(|s| !s.trim().is_empty()) {
                let key = (provider.to_string(), m.to_string());
                if guard.remove(&key).is_some() {
                    count += 1;
                }
            } else {
                let keys: Vec<(String, String)> = guard
                    .keys()
                    .filter(|(p, _)| p.eq_ignore_ascii_case(provider))
                    .cloned()
                    .collect();
                for k in keys {
                    if guard.remove(&k).is_some() {
                        count += 1;
                    }
                }
            }
        }
        count
    }

    /// Record a failed call, tripping the circuit breaker according to failure kind and `retry_after_sec`.
    pub fn record_failure(
        &self,
        provider: &str,
        model: &str,
        kind: FailureKind,
        reason: &str,
        retry_after_sec: Option<u64>,
    ) {
        let key = (provider.to_string(), model.to_string());
        if let Ok(mut guard) = self.breakers.write() {
            let prev = guard.get(&key).cloned().unwrap_or_default();
            let next = match kind {
                FailureKind::Auth => BreakerState::Open {
                    until: Instant::now() + Duration::from_secs(120),
                    reason: reason.to_string(),
                    failure_kind: kind,
                    trip_count: 1,
                },
                FailureKind::RateLimit => {
                    let wait = retry_after_sec.unwrap_or(60).clamp(1, 300);
                    let prev_trips = match prev {
                        BreakerState::Open { trip_count, .. }
                        | BreakerState::HalfOpen { trip_count } => trip_count,
                        _ => 0,
                    };
                    BreakerState::Open {
                        until: Instant::now() + Duration::from_secs(wait),
                        reason: reason.to_string(),
                        failure_kind: kind,
                        trip_count: prev_trips.saturating_add(1),
                    }
                }
                FailureKind::ServerError | FailureKind::Network | FailureKind::Timeout => {
                    match prev {
                        BreakerState::Closed {
                            consecutive_failures,
                        } => {
                            let next_fail = consecutive_failures.saturating_add(1);
                            if next_fail >= 3 {
                                BreakerState::Open {
                                    until: Instant::now() + Duration::from_secs(30),
                                    reason: reason.to_string(),
                                    failure_kind: kind,
                                    trip_count: 1,
                                }
                            } else {
                                BreakerState::Closed {
                                    consecutive_failures: next_fail,
                                }
                            }
                        }
                        BreakerState::HalfOpen { trip_count }
                        | BreakerState::Open { trip_count, .. } => {
                            let next_trips = trip_count.saturating_add(1);
                            let secs = match next_trips {
                                1 => 30,
                                2 => 60,
                                _ => 180,
                            };
                            BreakerState::Open {
                                until: Instant::now() + Duration::from_secs(secs),
                                reason: reason.to_string(),
                                failure_kind: kind,
                                trip_count: next_trips,
                            }
                        }
                    }
                }
                FailureKind::ToolLoop | FailureKind::Other => prev,
            };
            guard.insert(key, next);
        }
    }

    /// Check if a `(provider, model)` is currently callable (transitioning expired `Open` -> `HalfOpen`).
    pub fn is_healthy(&self, provider: &str, model: &str) -> bool {
        let key = (provider.to_string(), model.to_string());
        if let Ok(mut guard) = self.breakers.write() {
            if let Some(state) = guard.get_mut(&key) {
                if let BreakerState::Open {
                    until, trip_count, ..
                } = state
                {
                    if Instant::now() >= *until {
                        *state = BreakerState::HalfOpen {
                            trip_count: *trip_count,
                        };
                        return true;
                    }
                    return false;
                }
            }
        }
        true
    }

    /// Build a live snapshot of all configured models with circuit breaker status.
    pub fn snapshot(&self, options: &[ModelOption]) -> Vec<ModelPoolEntry> {
        let mut out = Vec::with_capacity(options.len());
        let now = Instant::now();
        let guard = self.breakers.read().ok();

        for opt in options {
            let (cost_tier, tags) = Self::infer_cost_and_tags(opt);
            let key = (opt.provider.clone(), opt.model.clone());
            let (circuit_state, cooldown_remaining_sec, last_failure_kind, last_error) =
                match guard.as_ref().and_then(|g| g.get(&key)) {
                    Some(BreakerState::Open {
                        until,
                        reason,
                        failure_kind,
                        ..
                    }) => {
                        let fk = Some(format!("{failure_kind:?}").to_ascii_lowercase());
                        if now >= *until {
                            ("half_open".into(), 0, fk, Some(reason.clone()))
                        } else {
                            (
                                "open".into(),
                                until.saturating_duration_since(now).as_secs().max(1),
                                fk,
                                Some(reason.clone()),
                            )
                        }
                    }
                    Some(BreakerState::HalfOpen { .. }) => ("half_open".into(), 0, None, None),
                    _ => ("closed".into(), 0, None, None),
                };

            out.push(ModelPoolEntry {
                provider: opt.provider.clone(),
                model: opt.model.clone(),
                dialect: opt.kind.clone(),
                context_window: opt.context_window.unwrap_or(32_768),
                supports_tools: opt.supports_tools.unwrap_or(true),
                supports_thinking: opt.supports_thinking.unwrap_or(false),
                cost_tier,
                tags,
                configured: opt.has_api_key,
                circuit_state,
                cooldown_remaining_sec,
                last_failure_kind,
                last_error,
            });
        }
        out
    }

    /// Strict runtime routing gate enforcing `multi_provider_routing`, `allowed_providers`,
    /// `max_cost_tier`, and circuit-breaker health.
    pub fn resolve_route(&self, req: RouteRequest<'_>) -> ResolvedRoute {
        let RouteRequest {
            swarm_cfg,
            options,
            primary_provider,
            primary_model,
            requested_provider,
            requested_model,
            fallback_specs,
        } = req;
        // 1. STRICT OPT-IN GATE: when OFF, NEVER dispatch to any other provider!
        if !swarm_cfg.multi_provider_routing {
            let clamped = if requested_provider
                .map(|p| !p.eq_ignore_ascii_case(primary_provider))
                .unwrap_or(false)
            {
                Some(format!(
                    "multi_provider_routing is OFF; clamped requested provider '{}' to active session model '{}/{}'",
                    requested_provider.unwrap_or(""),
                    primary_provider,
                    primary_model
                ))
            } else {
                None
            };
            return ResolvedRoute {
                provider: primary_provider.to_string(),
                model: primary_model.to_string(),
                clamped_notice: clamped,
            };
        }

        let is_allowed = |opt: &ModelOption| -> bool {
            if !opt.has_api_key {
                return false;
            }
            if !swarm_cfg.allowed_providers.is_empty()
                && !swarm_cfg
                    .allowed_providers
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case(&opt.provider))
            {
                return false;
            }
            let (tier, _) = Self::infer_cost_and_tags(opt);
            tier <= swarm_cfg.max_cost_tier
        };

        // 2. Check explicit requested provider/model
        if let Some(req_p) = requested_provider.filter(|s| !s.trim().is_empty()) {
            if let Some(opt) = options
                .iter()
                .find(|o| o.provider.eq_ignore_ascii_case(req_p))
            {
                if !is_allowed(opt) {
                    return ResolvedRoute {
                        provider: primary_provider.to_string(),
                        model: primary_model.to_string(),
                        clamped_notice: Some(format!(
                            "provider '{}' blocked by allowed_providers/max_cost_tier/key policy; using '{}/{}'",
                            req_p, primary_provider, primary_model
                        )),
                    };
                }
                let target_model = requested_model
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&opt.model);
                if self.is_healthy(&opt.provider, target_model) {
                    return ResolvedRoute {
                        provider: opt.provider.clone(),
                        model: target_model.to_string(),
                        clamped_notice: None,
                    };
                }
            }
        }

        // 3. Check primary if healthy
        if self.is_healthy(primary_provider, primary_model) {
            return ResolvedRoute {
                provider: primary_provider.to_string(),
                model: primary_model.to_string(),
                clamped_notice: None,
            };
        }

        // 4. Pick healthy fallback from `fallback_specs` ("provider/model" or "provider")
        for spec in fallback_specs {
            let (fb_p, fb_m) = match spec.split_once('/') {
                Some((p, m)) => (p.trim(), Some(m.trim())),
                None => (spec.trim(), None),
            };
            if let Some(opt) = options
                .iter()
                .find(|o| o.provider.eq_ignore_ascii_case(fb_p) && is_allowed(o))
            {
                let m = fb_m.unwrap_or(&opt.model);
                if self.is_healthy(&opt.provider, m) {
                    return ResolvedRoute {
                        provider: opt.provider.clone(),
                        model: m.to_string(),
                        clamped_notice: None,
                    };
                }
            }
        }

        // 5. Any healthy allowed pool candidate
        if let Some(opt) = options
            .iter()
            .find(|o| is_allowed(o) && self.is_healthy(&o.provider, &o.model))
        {
            return ResolvedRoute {
                provider: opt.provider.clone(),
                model: opt.model.clone(),
                clamped_notice: None,
            };
        }

        ResolvedRoute {
            provider: primary_provider.to_string(),
            model: primary_model.to_string(),
            clamped_notice: None,
        }
    }

    /// Pick the next healthy alternative excluding `(failed_provider, failed_model)`.
    pub fn pick_failover_candidate(
        &self,
        swarm_cfg: &SwarmConfig,
        options: &[ModelOption],
        failed_provider: &str,
        failed_model: &str,
        fallback_specs: &[String],
    ) -> Option<(String, String)> {
        if !swarm_cfg.multi_provider_routing || !swarm_cfg.auto_failover {
            return None;
        }
        let is_allowed = |opt: &ModelOption| -> bool {
            if !opt.has_api_key {
                return false;
            }
            if !swarm_cfg.allowed_providers.is_empty()
                && !swarm_cfg
                    .allowed_providers
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case(&opt.provider))
            {
                return false;
            }
            let (tier, _) = Self::infer_cost_and_tags(opt);
            tier <= swarm_cfg.max_cost_tier
        };

        for spec in fallback_specs {
            let (fb_p, fb_m) = match spec.split_once('/') {
                Some((p, m)) => (p.trim(), Some(m.trim())),
                None => (spec.trim(), None),
            };
            if let Some(opt) = options
                .iter()
                .find(|o| o.provider.eq_ignore_ascii_case(fb_p) && is_allowed(o))
            {
                let m = fb_m.unwrap_or(&opt.model);
                if !(opt.provider.eq_ignore_ascii_case(failed_provider) && m == failed_model)
                    && self.is_healthy(&opt.provider, m)
                {
                    return Some((opt.provider.clone(), m.to_string()));
                }
            }
        }

        for opt in options {
            if !is_allowed(opt) {
                continue;
            }
            if opt.provider.eq_ignore_ascii_case(failed_provider) && opt.model == failed_model {
                continue;
            }
            if self.is_healthy(&opt.provider, &opt.model) {
                return Some((opt.provider.clone(), opt.model.clone()));
            }
        }
        None
    }
}
