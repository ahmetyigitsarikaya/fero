//! Layer 1: Calibrated zero-latency local token estimator and strict separation
//! between `active_context_tokens` and `cumulative_session_tokens`.

use fero_protocol::{ContextProfile, ThinkingMode, TokenBreakdown, TokenTelemetry};

use crate::llm::types::{LlmMessage, LlmTool};

/// Fast deterministic token estimator calibrated against real provider `prompt_tokens`.
#[derive(Debug, Clone)]
pub struct TokenEstimator {
    /// Moving calibration ratio (`actual_prompt_tokens / estimated_tokens`), clamped to [0.6, 1.8].
    calibration_ratio: f64,
}

impl Default for TokenEstimator {
    fn default() -> Self {
        Self {
            calibration_ratio: 1.0,
        }
    }
}

impl TokenEstimator {
    pub fn estimate_str(&self, text: &str) -> u64 {
        if text.is_empty() {
            return 0;
        }
        // ~3.7 chars/token average for mixed code/prose + 4-token framing overhead.
        let raw = (text.len() as f64 / 3.7).ceil() * self.calibration_ratio;
        raw.max(1.0).round() as u64
    }

    pub fn estimate_tools(&self, tools: &[LlmTool]) -> u64 {
        let mut chars = 0usize;
        for t in tools {
            chars += t.name.len() + t.description.len() + t.parameters.to_string().len() + 24;
        }
        if chars == 0 {
            return 0;
        }
        ((chars as f64 / 3.7).ceil() * self.calibration_ratio)
            .max(1.0)
            .round() as u64
    }

    pub fn estimate_breakdown(
        &self,
        system_prompt: &str,
        tools: &[LlmTool],
        messages: &[LlmMessage],
    ) -> TokenBreakdown {
        let system = self.estimate_str(system_prompt);
        let tools_tok = self.estimate_tools(tools);
        let mut history = 0u64;
        let mut tool_outputs = 0u64;
        let mut vision = 0u64;

        for msg in messages {
            let mut msg_tok = self.estimate_str(msg.content.as_deref().unwrap_or("")) + 6;
            for tc in &msg.tool_calls {
                msg_tok += self.estimate_str(&tc.name) + self.estimate_str(&tc.arguments) + 8;
            }
            if !msg.images.is_empty() {
                // ~768 tokens per 720p image attachment.
                vision += (msg.images.len() as u64) * 768;
            }
            if msg.role == "tool" {
                tool_outputs += msg_tok;
            } else {
                history += msg_tok;
            }
        }

        TokenBreakdown {
            system,
            tools: tools_tok,
            history,
            tool_outputs,
            vision,
        }
    }

    pub fn calibrate(&mut self, estimated_prompt_tokens: u64, actual_prompt_tokens: u64) {
        if estimated_prompt_tokens < 64 || actual_prompt_tokens == 0 {
            return;
        }
        let observed = (actual_prompt_tokens as f64) / (estimated_prompt_tokens as f64);
        let clamped = observed.clamp(0.6, 1.8);
        self.calibration_ratio = (self.calibration_ratio * 0.7 + clamped * 0.3).clamp(0.6, 1.8);
    }

    pub fn calibration_ratio(&self) -> f64 {
        self.calibration_ratio
    }
}

/// Per-agent token accounting tracker.
#[derive(Debug, Clone)]
pub struct TokenTracker {
    pub estimator: TokenEstimator,
    pub context_window: u32,
    pub profile: ContextProfile,
    pub thinking_mode: ThinkingMode,
    pub cached_prefix_tokens: u64,
    pub saved_by_optimization_tokens: u64,
    pub cumulative_session_tokens: u64,
    pub latest_active_tokens: u64,
    pub latest_breakdown: TokenBreakdown,
}

impl TokenTracker {
    pub fn new(context_window: u32, profile: ContextProfile, thinking_mode: ThinkingMode) -> Self {
        Self {
            estimator: TokenEstimator::default(),
            context_window,
            profile,
            thinking_mode,
            cached_prefix_tokens: 0,
            saved_by_optimization_tokens: 0,
            cumulative_session_tokens: 0,
            latest_active_tokens: 0,
            latest_breakdown: TokenBreakdown::default(),
        }
    }

    pub fn record_preflight(
        &mut self,
        system_prompt: &str,
        tools: &[LlmTool],
        messages: &[LlmMessage],
    ) -> u64 {
        let breakdown = self
            .estimator
            .estimate_breakdown(system_prompt, tools, messages);
        let total = breakdown.system
            + breakdown.tools
            + breakdown.history
            + breakdown.tool_outputs
            + breakdown.vision;
        self.latest_breakdown = breakdown;
        self.latest_active_tokens = total;
        total
    }

    pub fn record_saved(&mut self, saved_tokens: u64) {
        self.saved_by_optimization_tokens = self
            .saved_by_optimization_tokens
            .saturating_add(saved_tokens);
    }

    pub fn record_api_usage(
        &mut self,
        estimated_active: u64,
        actual_prompt_tokens: Option<u64>,
        actual_completion_tokens: Option<u64>,
        cached_tokens: Option<u64>,
    ) {
        if let Some(prompt_tok) = actual_prompt_tokens {
            if prompt_tok > 0 {
                self.estimator.calibrate(estimated_active, prompt_tok);
                self.latest_active_tokens = prompt_tok;
                self.cumulative_session_tokens =
                    self.cumulative_session_tokens.saturating_add(prompt_tok);
                let est_sum = self.latest_breakdown.system
                    + self.latest_breakdown.tools
                    + self.latest_breakdown.history
                    + self.latest_breakdown.tool_outputs
                    + self.latest_breakdown.vision;
                if est_sum > 0 && est_sum != prompt_tok {
                    let ratio = (prompt_tok as f64) / (est_sum as f64);
                    let sys = ((self.latest_breakdown.system as f64) * ratio).round() as u64;
                    let tools = ((self.latest_breakdown.tools as f64) * ratio).round() as u64;
                    let hist = ((self.latest_breakdown.history as f64) * ratio).round() as u64;
                    let outs = ((self.latest_breakdown.tool_outputs as f64) * ratio).round() as u64;
                    let vis = ((self.latest_breakdown.vision as f64) * ratio).round() as u64;
                    let scaled_sum = sys + tools + hist + outs + vis;
                    let adj_tools = if scaled_sum < prompt_tok {
                        tools.saturating_add(prompt_tok - scaled_sum)
                    } else {
                        tools.saturating_sub(scaled_sum - prompt_tok)
                    };
                    self.latest_breakdown = TokenBreakdown {
                        system: sys,
                        tools: adj_tools,
                        history: hist,
                        tool_outputs: outs,
                        vision: vis,
                    };
                }
            }
        } else {
            self.cumulative_session_tokens = self
                .cumulative_session_tokens
                .saturating_add(estimated_active);
        }
        if let Some(comp) = actual_completion_tokens {
            self.cumulative_session_tokens = self.cumulative_session_tokens.saturating_add(comp);
        }
        if let Some(cached) = cached_tokens {
            self.cached_prefix_tokens = cached;
        }
    }

    pub fn snapshot(&self) -> TokenTelemetry {
        TokenTelemetry {
            active_context_tokens: self.latest_active_tokens,
            active_breakdown: self.latest_breakdown.clone(),
            cached_prefix_tokens: self.cached_prefix_tokens,
            saved_by_optimization_tokens: self.saved_by_optimization_tokens,
            cumulative_session_tokens: self.cumulative_session_tokens,
            context_window: self.context_window,
            profile: self.profile,
            thinking_mode: self.thinking_mode,
        }
    }
}
