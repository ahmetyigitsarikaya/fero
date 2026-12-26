//! 7-Layer Hybrid Context & Token Optimization Engine (`fero-core/src/context/`).

pub mod estimator;
pub mod handoff;
pub mod output_budgeter;
pub mod prefix_cache;
pub mod tool_projector;
pub mod window_compiler;
pub mod working_state;

use std::path::PathBuf;

use fero_protocol::{
    ContextBudget, ContextConfig, ContextProfile, InteractionMode, SessionKind, ThinkingConfig,
    TokenTelemetry,
};
use uuid::Uuid;

use crate::llm::types::{LlmMessage, LlmTool};

pub use estimator::{TokenEstimator, TokenTracker};
pub use output_budgeter::{read_spill_tool_spec, ToolOutputBudgeter};
pub use prefix_cache::{build_immutable_system_prefix, build_volatile_tail, upsert_volatile_tail};
pub use tool_projector::{enable_tool_group_spec, ScopedToolProjector};
pub use window_compiler::{compile_context_window, strip_think_tags};
pub use working_state::{build_compact_repo_map, perform_hard_reset, WorkingStateCard};

/// Unified per-run context optimization engine shared by main agents and sub-agents.
#[derive(Debug, Clone)]
pub struct ContextEngine {
    pub session_id: Uuid,
    pub fero_dir: PathBuf,
    pub workspace_root: String,
    pub session_kind: SessionKind,
    pub config: ContextConfig,
    pub budget: ContextBudget,
    pub thinking: ThinkingConfig,
    pub tracker: TokenTracker,
    pub projector: ScopedToolProjector,
    pub budgeter: ToolOutputBudgeter,
    pub working_state: WorkingStateCard,
    pub immutable_prefix: String,
    pub was_clamped: bool,
    pub is_chitchat: bool,
    pub total_skills_count: usize,
    pub suggested_skill_names: Vec<String>,
}

/// Initialization parameters for `ContextEngine`.
pub struct ContextEngineInit<'a> {
    pub session_id: Uuid,
    pub fero_dir: PathBuf,
    pub workspace_root: String,
    pub session_kind: SessionKind,
    pub config: ContextConfig,
    pub budget: ContextBudget,
    pub model_context_window: u32,
    pub thinking: ThinkingConfig,
    pub custom_instructions: Option<&'a str>,
}

impl ContextEngine {
    pub fn new(init: ContextEngineInit<'_>) -> Self {
        let ContextEngineInit {
            session_id,
            fero_dir,
            workspace_root,
            session_kind,
            config,
            budget,
            model_context_window,
            thinking,
            custom_instructions,
        } = init;
        let (clamped_budget, was_clamped) = budget.clamp_to_model_window(model_context_window);
        if was_clamped {
            tracing::warn!(
                session_id = %session_id,
                requested_hard_reset = budget.hard_reset_threshold_tokens,
                clamped_hard_reset = clamped_budget.hard_reset_threshold_tokens,
                model_context_window,
                "ContextBudget clamped to 80% safety ceiling of model context_window"
            );
        }
        let extended = matches!(
            clamped_budget.profile,
            ContextProfile::Extended | ContextProfile::MaxRecall
        );
        let tracker = TokenTracker::new(
            clamped_budget.context_window,
            clamped_budget.profile,
            thinking.mode,
        );
        let projector = ScopedToolProjector::new(
            &session_kind,
            config.enable_deferred_tool_groups,
            config.enable_schema_compaction,
        );
        let budgeter = ToolOutputBudgeter::for_session(
            &fero_dir,
            session_id,
            extended,
            config.enable_disk_spill,
        );
        let working_state = WorkingStateCard::load(&fero_dir, session_id).unwrap_or_default();
        let immutable_prefix = build_immutable_system_prefix(&session_kind, custom_instructions);

        Self {
            session_id,
            fero_dir,
            workspace_root,
            session_kind,
            config,
            budget: clamped_budget,
            thinking,
            tracker,
            projector,
            budgeter,
            working_state,
            immutable_prefix,
            was_clamped,
            is_chitchat: false,
            total_skills_count: 0,
            suggested_skill_names: Vec::new(),
        }
    }

    pub fn set_user_prompt(&mut self, prompt: &str) {
        self.is_chitchat = ScopedToolProjector::is_chitchat_prompt(prompt);
        self.projector.pre_route_prompt(prompt);
    }

    pub fn set_skill_context(&mut self, total_count: usize, suggested_names: Vec<String>) {
        self.total_skills_count = total_count;
        self.suggested_skill_names = suggested_names.into_iter().take(5).collect();
    }

    /// Run pre-flight optimization before an LLM call:
    /// - Project active vs. deferred tools (preserving 100% capability parity)
    /// - Strip historical `<think>` blocks, enforce Rolling Vision, mask old tool outputs
    /// - Inject single ephemeral volatile tail without mutating immutable prefix
    /// - Trigger clean Hard Reset if `active_context_tokens > hard_reset_threshold_tokens`
    ///
    /// Returns `(projected_tools, compiled_messages, estimated_active_tokens, hard_reset_info)`.
    pub fn prepare_request(
        &mut self,
        all_tools: Vec<LlmTool>,
        messages: &mut Vec<LlmMessage>,
        interaction_mode: Option<InteractionMode>,
    ) -> (Vec<LlmTool>, u64, Option<(u64, u64)>) {
        let (tools, micro_index) = self.projector.project(all_tools);

        // Layer 5: Observation masking + historical <think> stripping + Rolling Vision
        let saved = compile_context_window(
            messages,
            self.budget.mask_observations_after_turns.max(1) as usize,
            self.thinking.strip_historical_thinking && self.config.strip_historical_thinking,
            self.config.rolling_vision_max_frames.max(1) as usize,
            Some(&self.budgeter.spill_root),
        );
        self.tracker.record_saved(saved);

        // Layer 2: Replace single volatile tail block in-place
        let state_summary = if self.is_chitchat
            || (self.working_state.active_goal.is_empty()
                && self.working_state.modified_files.is_empty())
        {
            None
        } else {
            Some(self.working_state.format_compact())
        };
        let skill_catalog_line = if self.total_skills_count == 0 {
            None
        } else {
            Some(format!(
                "Yerel skill kataloğu: {} skill indekslendi. İhtiyaç halinde enable_tool_group(\"skills\") ile açıp search_skills(query) ve load_skill(name) kullan.",
                self.total_skills_count
            ))
        };
        let suggested_skills_line = if self.is_chitchat || self.suggested_skill_names.is_empty() {
            None
        } else {
            Some(format!(
                "İlgili skill önerileri: {}",
                self.suggested_skill_names.join(", ")
            ))
        };
        let volatile = build_volatile_tail(
            &self.workspace_root,
            interaction_mode,
            state_summary.as_deref(),
            micro_index.as_deref(),
            skill_catalog_line.as_deref(),
            suggested_skills_line.as_deref(),
        );
        upsert_volatile_tail(messages, &volatile);

        // Layer 1: Measure real active context occupancy
        let mut active_tokens =
            self.tracker
                .record_preflight(&self.immutable_prefix, &tools, messages);

        // Layer 6: Hard Context Reset if still over threshold
        let mut reset_info = None;
        if active_tokens > u64::from(self.budget.hard_reset_threshold_tokens) && messages.len() > 5
        {
            let before = active_tokens;
            let owned = std::mem::take(messages);
            *messages = perform_hard_reset(
                owned,
                &self.working_state,
                &self.fero_dir,
                self.session_id,
                3,
            );
            upsert_volatile_tail(messages, &volatile);
            active_tokens = self
                .tracker
                .record_preflight(&self.immutable_prefix, &tools, messages);
            self.tracker
                .record_saved(before.saturating_sub(active_tokens));
            reset_info = Some((before, active_tokens));
        }

        (tools, active_tokens, reset_info)
    }

    pub fn telemetry(&self) -> TokenTelemetry {
        self.tracker.snapshot()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::types::LlmToolCall;
    use serde_json::json;
    use tempfile::TempDir;

    #[test]
    fn two_word_prompt_stays_under_3500_tokens_and_prefix_is_byte_identical() {
        let dir = TempDir::new().unwrap();
        let mut engine = ContextEngine::new(ContextEngineInit {
            session_id: Uuid::new_v4(),
            fero_dir: dir.path().to_path_buf(),
            workspace_root: "/repo".into(),
            session_kind: SessionKind::MainWorkspace,
            config: ContextConfig::default(),
            budget: ContextBudget::balanced(),
            model_context_window: 65_536,
            thinking: ThinkingConfig::medium(),
            custom_instructions: None,
        });

        let all_tools = vec![
            LlmTool {
                name: "read_file".into(),
                description: "Read file.\nLong extra paragraph.".into(),
                parameters: json!({"type":"object","properties":{"path":{"type":"string","examples":["a.rs"]}},"required":["path"]}),
            },
            LlmTool {
                name: "browser_navigate".into(),
                description: "Navigate browser.".into(),
                parameters: json!({"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}),
            },
            LlmTool {
                name: "fi_click".into(),
                description: "Click desktop.".into(),
                parameters: json!({"type":"object","properties":{"x":{"type":"number"}},"required":["x"]}),
            },
        ];

        let mut msgs = vec![LlmMessage::text("user", "merhaba")];
        let (tools1, active1, _) = engine.prepare_request(all_tools.clone(), &mut msgs, None);
        assert!(
            active1 < 3500,
            "2-word prompt active tokens should be < 3500, got {active1}"
        );
        // Browser and fi_* are deferred in MainWorkspace until needed
        assert!(tools1.iter().any(|t| t.name == "read_file"));
        assert!(tools1.iter().any(|t| t.name == "enable_tool_group"));
        assert!(!tools1.iter().any(|t| t.name == "browser_navigate"));

        // Prefix & tools JSON must be byte-for-byte identical across consecutive turns
        let prefix1 = engine.immutable_prefix.clone();
        let tools_json1 = serde_json::to_string(&tools1).unwrap();
        msgs.push(LlmMessage::text("assistant", "Merhaba!"));
        msgs.push(LlmMessage::text("user", "nasılsın"));
        let (tools2, _, _) = engine.prepare_request(all_tools, &mut msgs, None);
        assert_eq!(engine.immutable_prefix, prefix1);
        assert_eq!(serde_json::to_string(&tools2).unwrap(), tools_json1);
    }

    #[test]
    fn historical_thinking_is_stripped_and_rolling_vision_keeps_max_one_frame() {
        let dir = TempDir::new().unwrap();
        let mut engine = ContextEngine::new(ContextEngineInit {
            session_id: Uuid::new_v4(),
            fero_dir: dir.path().to_path_buf(),
            workspace_root: "/repo".into(),
            session_kind: SessionKind::MainWorkspace,
            config: ContextConfig::default(),
            budget: ContextBudget::local_tight(),
            model_context_window: 32_768,
            thinking: ThinkingConfig::high(),
            custom_instructions: None,
        });

        let mut m1 = LlmMessage::text("assistant", "<think>secret huge reasoning</think>Done 1.");
        m1.tool_calls.push(LlmToolCall {
            id: "c1".into(),
            name: "read_file".into(),
            arguments: r#"{"path":"a.rs"}"#.into(),
        });

        let mut img1 = LlmMessage::text("user", "frame 1");
        img1.images.push(crate::llm::types::LlmImageAttachment {
            mime_type: "image/jpeg".into(),
            base64_data: "AAAA".into(),
        });
        let mut img2 = LlmMessage::text("user", "frame 2");
        img2.images.push(crate::llm::types::LlmImageAttachment {
            mime_type: "image/jpeg".into(),
            base64_data: "BBBB".into(),
        });

        let mut msgs = vec![
            LlmMessage::text("user", "start"),
            m1,
            LlmMessage::tool_result("c1", "line\n".repeat(400)),
            img1,
            img2,
        ];
        engine.prepare_request(vec![], &mut msgs, None);

        // Historical <think> stripped
        assert!(!msgs[1].content.as_deref().unwrap_or("").contains("<think>"));
        // Only 1 image remains across all messages
        let image_count: usize = msgs.iter().map(|m| m.images.len()).sum();
        assert_eq!(image_count, 1);
    }
}
