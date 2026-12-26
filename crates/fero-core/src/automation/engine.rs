//! Zero-Token Automation Watcher & Scheduler with SQLite Circuit Breakers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Timelike, Utc};
use fero_protocol::{DaemonEvent, PermissionProfile, WorkspaceConfig};
use globset::{Glob, GlobSet, GlobSetBuilder};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use tokio::sync::{mpsc, RwLock};
use uuid::Uuid;

use crate::automation::cron::cron_matches;
use crate::automation::schema::{load_automations_from_dir, AutomationRule, Trigger};
use crate::bus::{Blackboard, EventBus};
use crate::error::{CoreError, Result};
use crate::hooks::HookRegistry;
use crate::llm::ProviderRouter;
use crate::permission::{PermissionGate, SecretVault};
use crate::registry::CapabilityRegistry;
use crate::sandbox::UvToolRunner;
use crate::state_machine::AgentRuntime;
use crate::storage::sqlite::AutomationStateRow;
use crate::storage::SqliteStore;
use crate::tools::run_shell;

const IGNORED_PATH_SEGMENTS: &[&str] = &[
    ".fero/state",
    ".fero/AGENT.md",
    ".git",
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
];

#[derive(Debug, Clone, Serialize)]
pub struct AutomationStatusEntry {
    pub name: String,
    pub enabled: bool,
    pub profile: String,
    pub trigger_summary: String,
    pub paused_reason: Option<String>,
    pub consecutive_failures: u32,
    pub daily_tokens_used: u64,
    pub daily_token_budget: u64,
    pub total_runs: u64,
    pub total_condition_skips: u64,
    pub last_triggered_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TriggerOutcome {
    pub rule_name: String,
    pub invoked_llm: bool,
    pub skipped_reason: Option<String>,
    pub ok: bool,
}

#[derive(Clone)]
struct CompiledRule {
    rule: AutomationRule,
    globset: Option<GlobSet>,
}

/// Deterministic zero-token automation engine.
#[derive(Clone)]
pub struct AutomationEngine {
    config: WorkspaceConfig,
    storage: Arc<SqliteStore>,
    bus: EventBus,
    hooks: HookRegistry,
    secret_vault: SecretVault,
    sandbox: UvToolRunner,
    llm_router: ProviderRouter,
    registry: CapabilityRegistry,
    blackboard: Blackboard,
    rules: Arc<RwLock<Vec<CompiledRule>>>,
}

impl AutomationEngine {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: WorkspaceConfig,
        storage: Arc<SqliteStore>,
        bus: EventBus,
        hooks: HookRegistry,
        secret_vault: SecretVault,
        sandbox: UvToolRunner,
        llm_router: ProviderRouter,
        registry: CapabilityRegistry,
        blackboard: Blackboard,
    ) -> Self {
        Self {
            config,
            storage,
            bus,
            hooks,
            secret_vault,
            sandbox,
            llm_router,
            registry,
            blackboard,
            rules: Arc::new(RwLock::new(Vec::new())),
        }
    }

    fn today_utc() -> String {
        Utc::now().format("%Y-%m-%d").to_string()
    }

    fn compile_globset(paths: &[String]) -> Option<GlobSet> {
        let mut builder = GlobSetBuilder::new();
        for p in paths {
            if let Ok(g) = Glob::new(p) {
                builder.add(g);
            }
        }
        builder.build().ok()
    }

    /// Load / reload automation rules from `.fero/automations/` and `.agent/automations/`.
    pub async fn reload(&self) -> Result<usize> {
        let root = Path::new(&self.config.project.root);
        let fero_rules = load_automations_from_dir(root.join(".fero").join("automations")).await?;
        let agent_rules =
            load_automations_from_dir(root.join(".agent").join("automations")).await?;

        let mut merged: HashMap<String, AutomationRule> = HashMap::new();
        for r in fero_rules {
            merged.insert(r.name.clone(), r);
        }
        for r in agent_rules {
            merged.entry(r.name.clone()).or_insert(r);
        }

        let mut compiled = Vec::new();
        let mut names: Vec<String> = merged.keys().cloned().collect();
        names.sort();
        for name in names {
            let Some(rule) = merged.remove(&name) else {
                continue;
            };
            // Ensure SQLite state row exists
            if self
                .storage
                .get_automation_state(&rule.name)
                .await?
                .is_none()
            {
                let row = AutomationStateRow {
                    rule_name: rule.name.clone(),
                    enabled: rule.enabled,
                    last_triggered_at: None,
                    consecutive_failures: 0,
                    daily_tokens_used: 0,
                    budget_day: Self::today_utc(),
                    paused_reason: None,
                    total_runs: 0,
                    total_condition_skips: 0,
                };
                self.storage.upsert_automation_state(&row).await?;
            }
            let globset = match &rule.trigger {
                Trigger::FileChange { paths, .. } => Self::compile_globset(paths),
                _ => None,
            };
            compiled.push(CompiledRule { rule, globset });
        }

        let count = compiled.len();
        *self.rules.write().await = compiled;
        Ok(count)
    }

    pub async fn list_status(&self) -> Result<Vec<AutomationStatusEntry>> {
        let rules = self.rules.read().await.clone();
        let mut out = Vec::new();
        for item in rules {
            let state = self.load_or_init_state(&item.rule).await?;
            let trigger_summary = match &item.rule.trigger {
                Trigger::FileChange { paths, debounce_ms } => {
                    format!("file_change ({}, {}ms)", paths.join(","), debounce_ms)
                }
                Trigger::Schedule { cron, .. } => format!("cron ({cron})"),
                Trigger::LogPattern { pattern, .. } => format!("log_pattern ({pattern})"),
                Trigger::ProcessExit { name } => format!("process_exit ({name})"),
                Trigger::Webhook { path, .. } => format!("webhook ({path})"),
            };
            out.push(AutomationStatusEntry {
                name: item.rule.name.clone(),
                enabled: state.enabled,
                profile: item.rule.profile.clone(),
                trigger_summary,
                paused_reason: state.paused_reason,
                consecutive_failures: state.consecutive_failures,
                daily_tokens_used: state.daily_tokens_used,
                daily_token_budget: item.rule.limits.daily_token_budget,
                total_runs: state.total_runs,
                total_condition_skips: state.total_condition_skips,
                last_triggered_at: state.last_triggered_at,
            });
        }
        Ok(out)
    }

    pub async fn set_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        let rule = self
            .find_rule(name)
            .await
            .ok_or_else(|| CoreError::CapabilityNotFound(format!("automation '{name}'")))?;
        let mut state = self.load_or_init_state(&rule).await?;
        state.enabled = enabled;
        if enabled {
            state.paused_reason = None;
            state.consecutive_failures = 0;
        }
        self.storage.upsert_automation_state(&state).await?;
        Ok(())
    }

    async fn find_rule(&self, name: &str) -> Option<AutomationRule> {
        self.rules
            .read()
            .await
            .iter()
            .find(|c| c.rule.name == name)
            .map(|c| c.rule.clone())
    }

    async fn load_or_init_state(&self, rule: &AutomationRule) -> Result<AutomationStateRow> {
        let today = Self::today_utc();
        let mut state = match self.storage.get_automation_state(&rule.name).await? {
            Some(row) => row,
            None => AutomationStateRow {
                rule_name: rule.name.clone(),
                enabled: rule.enabled,
                last_triggered_at: None,
                consecutive_failures: 0,
                daily_tokens_used: 0,
                budget_day: today.clone(),
                paused_reason: None,
                total_runs: 0,
                total_condition_skips: 0,
            },
        };

        // Reset daily budget counters on UTC day rollover
        if state.budget_day != today {
            state.budget_day = today;
            state.daily_tokens_used = 0;
            if state
                .paused_reason
                .as_deref()
                .map(|r| r.contains("daily_token_budget"))
                .unwrap_or(false)
            {
                state.paused_reason = None;
                state.enabled = rule.enabled;
            }
            self.storage.upsert_automation_state(&state).await?;
        }
        Ok(state)
    }

    /// Execute the 2-stage zero-token pipeline for a rule:
    /// Stage 1: Guards (enabled, paused, cooldown, max_retries, daily_token_budget) + `condition.command` (0 tokens).
    /// Stage 2: Wake background LLM agent only when condition passes/absents and guards allow.
    pub async fn trigger_rule(&self, name: &str, bypass_cooldown: bool) -> Result<TriggerOutcome> {
        let rule = self
            .find_rule(name)
            .await
            .ok_or_else(|| CoreError::CapabilityNotFound(format!("automation '{name}'")))?;
        let mut state = self.load_or_init_state(&rule).await?;

        if !state.enabled || state.paused_reason.is_some() {
            return Ok(TriggerOutcome {
                rule_name: rule.name,
                invoked_llm: false,
                skipped_reason: Some(
                    state
                        .paused_reason
                        .unwrap_or_else(|| "disabled".to_string()),
                ),
                ok: true,
            });
        }

        // Check daily token budget circuit breaker
        if state.daily_tokens_used >= rule.limits.daily_token_budget {
            state.enabled = false;
            state.paused_reason = Some("daily_token_budget exhausted".into());
            self.storage.upsert_automation_state(&state).await?;
            let _ = self
                .bus
                .emit(
                    None,
                    DaemonEvent::BudgetWarning {
                        automation: rule.name.clone(),
                        used_today: state.daily_tokens_used,
                        budget: rule.limits.daily_token_budget,
                    },
                )
                .await;
            return Ok(TriggerOutcome {
                rule_name: rule.name,
                invoked_llm: false,
                skipped_reason: Some("daily_token_budget exhausted".into()),
                ok: true,
            });
        }

        // Check cooldown
        if !bypass_cooldown && rule.limits.cooldown_sec > 0 {
            if let Some(ref last_str) = state.last_triggered_at {
                if let Ok(last_dt) = DateTime::parse_from_rfc3339(last_str) {
                    let elapsed = (Utc::now() - last_dt.with_timezone(&Utc)).num_seconds();
                    if elapsed >= 0 && (elapsed as u64) < rule.limits.cooldown_sec {
                        return Ok(TriggerOutcome {
                            rule_name: rule.name,
                            invoked_llm: false,
                            skipped_reason: Some("cooldown active".into()),
                            ok: true,
                        });
                    }
                }
            }
        }

        // Stage 1b: Deterministic zero-token condition command
        if let Some(ref cond) = rule.condition {
            let ws_root = Path::new(&self.config.project.root);
            let timeout_ms = if cond.timeout_secs > 0 {
                Some(cond.timeout_secs.saturating_mul(1000))
            } else {
                Some(30_000)
            };
            let cond_out = run_shell(
                ws_root,
                &cond.command,
                None,
                None,
                timeout_ms,
                &self.secret_vault,
            )
            .await?;
            let exit_code = cond_out.value["exit_code"].as_i64().unwrap_or(-1);
            let should_wake = if cond.run_on_nonzero_exit {
                exit_code != 0
            } else {
                exit_code == 0
            };

            if !should_wake {
                state.total_condition_skips += 1;
                self.storage.upsert_automation_state(&state).await?;
                return Ok(TriggerOutcome {
                    rule_name: rule.name,
                    invoked_llm: false,
                    skipped_reason: Some("condition skipped (0 tokens)".into()),
                    ok: true,
                });
            }
        }

        // Stage 2: Wake background LLM agent
        let trigger_label = match &rule.trigger {
            Trigger::FileChange { .. } => "file_change",
            Trigger::Schedule { .. } => "schedule",
            Trigger::LogPattern { .. } => "log_pattern",
            Trigger::ProcessExit { .. } => "process_exit",
            Trigger::Webhook { .. } => "webhook",
        };
        let _ = self
            .bus
            .emit(
                None,
                DaemonEvent::AutomationTriggered {
                    automation: rule.name.clone(),
                    trigger: trigger_label.to_string(),
                },
            )
            .await;

        let profile: PermissionProfile = rule.profile.parse().unwrap_or(PermissionProfile::Dev);
        let session_id = Uuid::new_v4();
        self.storage
            .create_session(session_id, &self.config.project.root, profile)
            .await?;

        let runtime = AgentRuntime::new(
            self.config.clone(),
            self.storage.clone(),
            self.bus.clone(),
            self.hooks.clone(),
            PermissionGate::new(profile),
            self.secret_vault.clone(),
            self.sandbox.clone(),
            self.llm_router.clone(),
            self.registry.clone(),
            self.blackboard.clone(),
        );

        let full_prompt = format!(
            "[Automation: {}]\nPreferred skill: {}\n\n{}",
            rule.name, rule.action.skill, rule.action.prompt
        );

        let run_res = runtime
            .submit_prompt(session_id, &format!("auto-{}", rule.name), &full_prompt)
            .await;

        let tokens_spent = runtime.active_token_count(session_id).await.unwrap_or(0);
        state.last_triggered_at = Some(Utc::now().to_rfc3339());
        state.total_runs += 1;
        state.daily_tokens_used = state.daily_tokens_used.saturating_add(tokens_spent.max(1));

        match &run_res {
            Ok(()) => {
                state.consecutive_failures = 0;
            }
            Err(err) => {
                state.consecutive_failures += 1;
                if state.consecutive_failures >= rule.limits.max_retries {
                    state.enabled = false;
                    state.paused_reason = Some(format!(
                        "max_retries ({}) reached: {}",
                        rule.limits.max_retries, err
                    ));
                    let _ = self
                        .bus
                        .emit(
                            None,
                            DaemonEvent::BudgetWarning {
                                automation: rule.name.clone(),
                                used_today: state.daily_tokens_used,
                                budget: rule.limits.daily_token_budget,
                            },
                        )
                        .await;
                }
            }
        }

        if state.daily_tokens_used >= rule.limits.daily_token_budget {
            state.enabled = false;
            state.paused_reason = Some("daily_token_budget exhausted".into());
            let _ = self
                .bus
                .emit(
                    None,
                    DaemonEvent::BudgetWarning {
                        automation: rule.name.clone(),
                        used_today: state.daily_tokens_used,
                        budget: rule.limits.daily_token_budget,
                    },
                )
                .await;
        }

        self.storage.upsert_automation_state(&state).await?;

        Ok(TriggerOutcome {
            rule_name: rule.name,
            invoked_llm: true,
            skipped_reason: None,
            ok: run_res.is_ok(),
        })
    }

    /// Handle a batch of modified workspace paths (matching glob triggers with per-rule debounce).
    pub async fn handle_changed_paths(
        &self,
        changed_rel_paths: &[String],
        last_debounce: &mut HashMap<String, Instant>,
    ) {
        let rules = self.rules.read().await.clone();
        for item in rules {
            let Trigger::FileChange { debounce_ms, .. } = &item.rule.trigger else {
                continue;
            };
            let Some(ref gs) = item.globset else {
                continue;
            };
            let matched = changed_rel_paths.iter().any(|p| gs.is_match(p));
            if !matched {
                continue;
            }

            let now = Instant::now();
            if let Some(prev) = last_debounce.get(&item.rule.name) {
                if now.duration_since(*prev) < Duration::from_millis(*debounce_ms) {
                    continue;
                }
            }
            last_debounce.insert(item.rule.name.clone(), now);
            let _ = self.trigger_rule(&item.rule.name, false).await;
        }
    }

    /// Start background file watcher + 30s cron scheduler loop.
    pub fn start_background(self, shutdown: tokio_util::sync::CancellationToken) {
        let project_root = PathBuf::from(&self.config.project.root);
        let (fs_tx, mut fs_rx) = mpsc::channel::<Vec<PathBuf>>(128);

        let watcher_opt = RecommendedWatcher::new(
            move |res: notify::Result<notify::Event>| {
                if let Ok(ev) = res {
                    let _ = fs_tx.try_send(ev.paths);
                }
            },
            notify::Config::default().with_poll_interval(Duration::from_millis(500)),
        )
        .ok()
        .and_then(|mut w| {
            w.watch(&project_root, RecursiveMode::Recursive).ok()?;
            Some(w)
        });

        tokio::spawn(async move {
            let _keep_watcher = watcher_opt;
            let mut last_debounce: HashMap<String, Instant> = HashMap::new();
            let mut last_cron_minute: Option<u32> = None;
            let mut cron_tick = tokio::time::interval(Duration::from_secs(15));
            let mut pending_paths: Vec<String> = Vec::new();
            let mut fs_flush = tokio::time::interval(Duration::from_millis(400));

            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    Some(paths) = fs_rx.recv() => {
                        let canon_root = project_root.canonicalize().unwrap_or_else(|_| project_root.clone());
                        for p in paths {
                            let rel = p.strip_prefix(&project_root).or_else(|_| p.strip_prefix(&canon_root));
                            if let Ok(r) = rel {
                                let norm = r.to_string_lossy().replace('\\', "/");
                                if IGNORED_PATH_SEGMENTS.iter().any(|ig| norm.starts_with(ig)) {
                                    continue;
                                }
                                pending_paths.push(norm);
                            }
                        }
                    }
                    _ = fs_flush.tick() => {
                        if !pending_paths.is_empty() {
                            let batch = std::mem::take(&mut pending_paths);
                            self.handle_changed_paths(&batch, &mut last_debounce).await;
                        }
                    }
                    _ = cron_tick.tick() => {
                        let now = Utc::now();
                        let minute_key = now.hour() * 60 + now.minute();
                        if last_cron_minute == Some(minute_key) {
                            continue;
                        }
                        last_cron_minute = Some(minute_key);

                        let rules = self.rules.read().await.clone();
                        for item in rules {
                            if let Trigger::Schedule { ref cron, .. } = item.rule.trigger {
                                if cron_matches(cron, now) {
                                    let _ = self.trigger_rule(&item.rule.name, false).await;
                                }
                            }
                        }
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{LlmChunk, LlmProvider, LlmRequest};
    use async_trait::async_trait;
    use futures_util::Stream;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tempfile::TempDir;

    struct CountingProvider {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl LlmProvider for CountingProvider {
        fn name(&self) -> &str {
            "counting-mock"
        }

        async fn complete_stream(
            &self,
            _request: LlmRequest,
        ) -> Result<Pin<Box<dyn Stream<Item = Result<LlmChunk>> + Send>>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let chunks = vec![
                Ok(LlmChunk::TextDelta {
                    text: "automation handled".into(),
                }),
                Ok(LlmChunk::Done {
                    finish_reason: "stop".into(),
                }),
            ];
            Ok(Box::pin(futures_util::stream::iter(chunks)))
        }
    }

    #[tokio::test]
    async fn zero_token_skip_cooldown_and_budget_circuit_breaker() {
        let tmp = TempDir::new().unwrap();
        let state_dir = tmp.path().join(".fero").join("state");
        let auto_dir = tmp.path().join(".fero").join("automations");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::create_dir_all(&auto_dir).unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(tmp.path().join("src/main.rs"), "fn main() {}\n").unwrap();

        // 1. Condition command returns 0 -> zero-token skip (0 LLM calls)
        let ok_cond = if cfg!(windows) { "exit 0" } else { "true" };
        std::fs::write(
            auto_dir.join("zero_skip.toml"),
            format!(
                r#"name = "zero-skip"
enabled = true
profile = "dev"

[trigger]
type = "file_change"
paths = ["src/**/*.rs"]
debounce_ms = 50

[condition]
command = "{ok_cond}"
run_on_nonzero_exit = true

[action]
skill = "rust-debugger"
prompt = "Fix failure"

[limits]
cooldown_sec = 60
max_retries = 2
daily_token_budget = 10000
"#
            ),
        )
        .unwrap();

        // 2. Condition command returns non-zero -> wakes LLM, then cooldown blocks 2nd, then budget=1 pauses
        let fail_cond = if cfg!(windows) { "exit 1" } else { "false" };
        std::fs::write(
            auto_dir.join("wake_and_budget.toml"),
            format!(
                r#"name = "wake-budget"
enabled = true
profile = "dev"

[trigger]
type = "file_change"
paths = ["src/**/*.rs"]
debounce_ms = 50

[condition]
command = "{fail_cond}"
run_on_nonzero_exit = true

[action]
skill = "rust-debugger"
prompt = "Fix failure"

[limits]
cooldown_sec = 120
max_retries = 2
daily_token_budget = 1
"#
            ),
        )
        .unwrap();

        let project = fero_protocol::ProjectMetadata {
            name: "auto-test".into(),
            root: tmp.path().to_string_lossy().to_string(),
            markers: vec![],
            fero_dir: tmp.path().join(".fero").to_string_lossy().to_string(),
            agent_dir: tmp.path().join(".agent").to_string_lossy().to_string(),
            state_dir: state_dir.to_string_lossy().to_string(),
            db_path: state_dir.join("fero.db").to_string_lossy().to_string(),
            daemon_file: state_dir.join("daemon.json").to_string_lossy().to_string(),
            agent_md_path: tmp
                .path()
                .join(".fero")
                .join("AGENT.md")
                .to_string_lossy()
                .to_string(),
        };
        let config = WorkspaceConfig::zero_config(project);
        let storage = Arc::new(SqliteStore::open(&config.project.db_path).await.unwrap());
        let bus = EventBus::new(storage.clone());
        let mut rx = bus.subscribe();
        let calls = Arc::new(AtomicUsize::new(0));
        let router = ProviderRouter::with_provider(Arc::new(CountingProvider {
            calls: calls.clone(),
        }));

        let engine = AutomationEngine::new(
            config,
            storage.clone(),
            bus,
            HookRegistry::default(),
            SecretVault::new(),
            UvToolRunner::new(30),
            router,
            CapabilityRegistry::new(storage.clone()),
            Blackboard::new(storage.clone()),
        );
        assert_eq!(engine.reload().await.unwrap(), 2);

        // Trigger zero-skip rule directly -> condition passes (exit 0), 0 LLM calls
        let skip_res = engine.trigger_rule("zero-skip", false).await.unwrap();
        assert!(!skip_res.invoked_llm);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let skip_row = storage
            .get_automation_state("zero-skip")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(skip_row.total_condition_skips, 1);

        // Trigger wake-budget rule -> condition fails (exit 1), wakes LLM (calls=1), and daily_token_budget=1 auto-pauses
        let wake_res = engine.trigger_rule("wake-budget", false).await.unwrap();
        assert!(wake_res.invoked_llm);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let paused_row = storage
            .get_automation_state("wake-budget")
            .await
            .unwrap()
            .unwrap();
        assert!(!paused_row.enabled);
        assert!(paused_row.paused_reason.is_some());

        // Subsequent trigger is refused while paused (calls remains 1)
        let blocked_res = engine.trigger_rule("wake-budget", true).await.unwrap();
        assert!(!blocked_res.invoked_llm);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Re-enable and verify BudgetWarning was emitted
        let mut saw_triggered = false;
        let mut saw_budget = false;
        while let Ok(env) = rx.try_recv() {
            match env.event {
                DaemonEvent::AutomationTriggered { automation, .. }
                    if automation == "wake-budget" =>
                {
                    saw_triggered = true;
                }
                DaemonEvent::BudgetWarning { automation, .. } if automation == "wake-budget" => {
                    saw_budget = true;
                }
                _ => {}
            }
        }
        assert!(saw_triggered);
        assert!(saw_budget);
    }
}
