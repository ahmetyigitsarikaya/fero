//! Live benchmark runner and side-by-side model comparison for Fero.
//!
//! Executes built-in or filtered `EvalCase` workloads inside isolated temporary
//! workspaces against a real `Daemon` instance (live or mock provider),
//! verifies expected artifacts and verification commands, aggregates telemetry
//! from the JSONL trace log, and renders GitHub-flavored Markdown comparison
//! scorecards across two model runs.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use fero_protocol::{
    AgentState, DaemonEvent, LoopExitReason, PermissionProfile, ProviderConfig, WorkspaceConfig,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    aggregate_report, builtin_benchmark_suite, replay_jsonl_trace, EvalCase, EvalMetrics,
    EvalSummaryReport,
};
use crate::error::{CoreError, Result};
use crate::process_util::{configure_hidden_tokio_command, set_clean_current_dir_tokio};

/// Default per-case wall-clock timeout in seconds.
const DEFAULT_EVAL_TIMEOUT_SECS: u64 = 180;

/// Configuration for running one or more live Fero benchmark cases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalRunConfig {
    /// Optional provider ID override (e.g. `"openai"`, `"anthropic"`, `"local-llama"`).
    #[serde(default)]
    pub provider: Option<String>,
    /// Optional model ID override applied to the active provider.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional case ID filter; when `None`, all built-in cases are executed.
    #[serde(default)]
    pub case_filter: Option<String>,
    /// When `true`, forces the offline deterministic mock provider and skips `verify_command`.
    #[serde(default)]
    pub mock: bool,
    /// Per-case timeout in seconds (defaults to `180`).
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
}

fn default_timeout_secs() -> u64 {
    DEFAULT_EVAL_TIMEOUT_SECS
}

impl Default for EvalRunConfig {
    fn default() -> Self {
        Self {
            provider: None,
            model: None,
            case_filter: None,
            mock: false,
            timeout_secs: DEFAULT_EVAL_TIMEOUT_SECS,
        }
    }
}

/// RAII cleanup guard for an isolated temporary benchmark workspace directory.
struct TempWorkspaceGuard {
    path: PathBuf,
}

impl TempWorkspaceGuard {
    fn create(case_id: &str) -> Result<Self> {
        let sanitized_id: String = case_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let dir_name = format!("fero-eval-{}-{}", sanitized_id, Uuid::new_v4().simple());
        let path = std::env::temp_dir().join(dir_name);
        std::fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempWorkspaceGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Live telemetry collected from the daemon's `EventBus` while a benchmark case runs.
#[derive(Debug, Default)]
struct LiveBusStats {
    turns: usize,
    prompt_tokens: u64,
    completion_tokens: u64,
    duration_ms: u64,
    tool_calls: usize,
    tool_errors: usize,
    stall_count: usize,
    loop_breaks: usize,
    retries: usize,
    exit_reason: Option<String>,
    agent_failed: bool,
    saw_terminal: bool,
}

impl LiveBusStats {
    fn observe(&mut self, session_id: Uuid, agent_id: &str, event: &DaemonEvent) {
        match event {
            DaemonEvent::TurnTelemetry {
                agent_id: ev_agent,
                duration_ms,
                prompt_tokens,
                completion_tokens,
                ..
            } if ev_agent == agent_id => {
                self.turns = self.turns.saturating_add(1);
                self.duration_ms = self.duration_ms.saturating_add(*duration_ms);
                self.prompt_tokens = self.prompt_tokens.saturating_add(*prompt_tokens);
                self.completion_tokens = self.completion_tokens.saturating_add(*completion_tokens);
            }
            DaemonEvent::ToolCallFinished { ok, .. } => {
                self.tool_calls = self.tool_calls.saturating_add(1);
                if !ok {
                    self.tool_errors = self.tool_errors.saturating_add(1);
                }
            }
            DaemonEvent::LoopBreakerTriggered {
                session_id: sid, ..
            } if *sid == session_id => {
                self.loop_breaks = self.loop_breaks.saturating_add(1);
            }
            DaemonEvent::CompletionNudge {
                session_id: sid, ..
            } if *sid == session_id => {
                self.retries = self.retries.saturating_add(1);
            }
            DaemonEvent::LoopExited {
                session_id: sid,
                reason,
            } if *sid == session_id => {
                if matches!(reason, LoopExitReason::StreamStallTimeout { .. }) {
                    self.stall_count = self.stall_count.saturating_add(1);
                }
                self.agent_failed = !loop_exit_is_success(reason);
                self.exit_reason = Some(format_loop_exit_reason(reason));
                self.saw_terminal = true;
            }
            DaemonEvent::AgentStateChanged {
                agent_id: ev_agent,
                current,
                reason,
                ..
            } if ev_agent == agent_id => {
                if matches!(
                    current,
                    AgentState::Idle
                        | AgentState::Completed
                        | AgentState::Failed
                        | AgentState::Cancelled
                ) {
                    if matches!(current, AgentState::Failed | AgentState::Cancelled) {
                        self.agent_failed = true;
                    }
                    if self.exit_reason.is_none() {
                        self.exit_reason = reason
                            .clone()
                            .or_else(|| Some(format!("AgentState::{current}")));
                    }
                    self.saw_terminal = true;
                }
            }
            _ => {}
        }
    }
}

/// Apply `EvalRunConfig` provider/model/mock overrides onto a resolved `WorkspaceConfig`.
fn apply_eval_overrides(config: &mut WorkspaceConfig, cfg: &EvalRunConfig) -> Result<()> {
    // Isolated benchmark workspaces run autonomously without interactive permission prompts.
    config.default_profile = PermissionProfile::Turbo;

    let provider_override = cfg
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let model_override = cfg
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if cfg.mock || provider_override.is_some_and(|p| p.eq_ignore_ascii_case("mock")) {
        let mut mock = ProviderConfig::mock();
        if let Some(model) = model_override {
            mock.model = model.to_string();
        }
        config.active_provider = Some(mock.id.clone());
        config.providers = vec![mock];
        return Ok(());
    }

    if let Some(provider_id) = provider_override {
        if config.providers.iter().any(|p| p.id == provider_id) {
            config.active_provider = Some(provider_id.to_string());
        } else {
            return Err(CoreError::Config(format!(
                "eval provider '{provider_id}' not found in configured providers"
            )));
        }
    }

    if let Some(model) = model_override {
        let active_idx = config
            .active_provider
            .as_deref()
            .and_then(|id| config.providers.iter().position(|p| p.id == id))
            .unwrap_or(0);
        if let Some(entry) = config.providers.get_mut(active_idx) {
            entry.model = model.to_string();
        }
    }

    Ok(())
}

/// Run a single `EvalCase` inside an isolated temporary workspace and return its `EvalMetrics`.
pub async fn run_benchmark_case(case: &EvalCase, cfg: &EvalRunConfig) -> Result<EvalMetrics> {
    const EVAL_AGENT_ID: &str = "eval-agent";

    // Declare guard first so it is dropped AFTER `daemon` releases SQLite handles on Windows.
    let workspace_guard = TempWorkspaceGuard::create(&case.id)?;
    let workspace_root = workspace_guard.path().to_path_buf();

    let mut config = crate::config::resolve_zero_config(Some(workspace_root.clone())).await?;
    apply_eval_overrides(&mut config, cfg)?;

    let daemon = crate::Daemon::new(config).await?;
    let session_id = Uuid::new_v4();
    daemon
        .storage
        .create_session(
            session_id,
            &daemon.config.project.root,
            PermissionProfile::Turbo,
        )
        .await?;

    let mut rx = daemon.bus.subscribe();
    let timeout_secs = cfg.timeout_secs.max(1);
    let timeout_dur = Duration::from_secs(timeout_secs);
    let wall_started = Instant::now();

    let state_machine = daemon.state_machine.clone();
    let prompt_text = case.prompt.clone();
    let mut prompt_handle = tokio::spawn(async move {
        state_machine
            .submit_prompt(session_id, EVAL_AGENT_ID, &prompt_text)
            .await
    });

    let mut bus_stats = LiveBusStats::default();
    let mut timed_out = false;
    let mut prompt_error: Option<String> = None;
    let deadline = tokio::time::Instant::now() + timeout_dur;
    let sleep = tokio::time::sleep_until(deadline);
    tokio::pin!(sleep);

    loop {
        tokio::select! {
            biased;
            res = &mut prompt_handle => {
                match res {
                    Ok(Ok(())) => {}
                    Ok(Err(err)) => {
                        bus_stats.agent_failed = true;
                        prompt_error = Some(err.to_string());
                    }
                    Err(join_err) => {
                        bus_stats.agent_failed = true;
                        prompt_error = Some(format!("eval agent task failed: {join_err}"));
                    }
                }
                drain_bus_events(&mut rx, session_id, EVAL_AGENT_ID, &mut bus_stats);
                break;
            }
            ev = rx.recv() => {
                match ev {
                    Ok(env) => {
                        if env.session_id.is_none() || env.session_id == Some(session_id) {
                            bus_stats.observe(session_id, EVAL_AGENT_ID, &env.event);
                        }
                        if bus_stats.saw_terminal {
                            // Allow a short grace window for `submit_prompt` to finish flushing telemetry.
                            if let Ok(join_res) = tokio::time::timeout(
                                Duration::from_secs(2),
                                &mut prompt_handle,
                            )
                            .await
                            {
                                match join_res {
                                    Ok(Ok(())) => {}
                                    Ok(Err(err)) => {
                                        bus_stats.agent_failed = true;
                                        prompt_error = Some(err.to_string());
                                    }
                                    Err(join_err) => {
                                        bus_stats.agent_failed = true;
                                        prompt_error = Some(format!("eval agent task failed: {join_err}"));
                                    }
                                }
                            } else {
                                daemon.state_machine.cancel_session(session_id).await;
                                prompt_handle.abort();
                            }
                            drain_bus_events(&mut rx, session_id, EVAL_AGENT_ID, &mut bus_stats);
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            () = &mut sleep => {
                timed_out = true;
                bus_stats.agent_failed = true;
                bus_stats.exit_reason = Some(format!("EvalTimeout({timeout_secs}s)"));
                daemon.state_machine.cancel_session(session_id).await;
                prompt_handle.abort();
                break;
            }
        }
    }

    let wall_duration_ms = wall_started.elapsed().as_millis() as u64;

    // 1. Check `expected_files` existence in the isolated workspace.
    let missing_files: Vec<String> = case
        .expected_files
        .iter()
        .filter(|rel| !workspace_root.join(rel).exists())
        .cloned()
        .collect();
    let files_ok = missing_files.is_empty();

    // 2. Run `verify_command` when present and not in mock mode.
    let verify_outcome = if let (Some(cmd_str), false) = (case.verify_command.as_deref(), cfg.mock)
    {
        let verify_timeout = Duration::from_secs(timeout_secs.clamp(15, 120));
        Some(run_verify_command(cmd_str, &workspace_root, verify_timeout).await)
    } else {
        None
    };

    // 3. Replay telemetry from the daemon's session JSONL log and merge with live checks.
    let log_path = daemon.telemetry.current_log_file();
    let mut metrics = if log_path.exists() {
        replay_jsonl_trace(&log_path)
            .unwrap_or_else(|_| empty_metrics(&case.id, log_path.display().to_string()))
    } else {
        empty_metrics(&case.id, log_path.display().to_string())
    };

    // Drop daemon explicitly before `workspace_guard` drops so SQLite handles close cleanly on Windows.
    drop(daemon);

    metrics.case_id = case.id.clone();
    metrics.turns = metrics.turns.max(bus_stats.turns);
    metrics.prompt_tokens = metrics.prompt_tokens.max(bus_stats.prompt_tokens);
    metrics.completion_tokens = metrics.completion_tokens.max(bus_stats.completion_tokens);
    metrics.total_tokens = metrics
        .prompt_tokens
        .saturating_add(metrics.completion_tokens);
    metrics.duration_ms = metrics
        .duration_ms
        .max(bus_stats.duration_ms)
        .max(wall_duration_ms);
    metrics.tool_calls = metrics.tool_calls.max(bus_stats.tool_calls);
    metrics.tool_errors = metrics.tool_errors.max(bus_stats.tool_errors);
    metrics.stall_count = metrics.stall_count.max(bus_stats.stall_count);
    metrics.loop_breaks = metrics.loop_breaks.max(bus_stats.loop_breaks);
    metrics.retries = metrics.retries.max(bus_stats.retries);

    if let Some(err) = prompt_error {
        metrics.exit_reason = Some(format!("AgentError: {err}"));
    } else if let Some(reason) = bus_stats.exit_reason {
        metrics.exit_reason = Some(reason);
    }

    let verify_ok = match &verify_outcome {
        Some(Ok(())) => true,
        Some(Err(reason)) => {
            if metrics.exit_reason.is_none() || !bus_stats.agent_failed {
                metrics.exit_reason = Some(reason.clone());
            }
            false
        }
        None => true,
    };

    if !files_ok && !timed_out && !bus_stats.agent_failed && verify_ok {
        metrics.exit_reason = Some(format!(
            "MissingExpectedFiles({})",
            missing_files.join(", ")
        ));
    }

    metrics.passed = !timed_out && !bus_stats.agent_failed && files_ok && verify_ok;

    drop(workspace_guard);
    Ok(metrics)
}

/// Filter `builtin_benchmark_suite()` by `cfg.case_filter`, run each matching case,
/// and return the aggregated `EvalSummaryReport`.
pub async fn run_benchmark_suite(cfg: &EvalRunConfig) -> Result<EvalSummaryReport> {
    let suite = builtin_benchmark_suite();
    let selected: Vec<EvalCase> = match cfg
        .case_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(filter) => {
            let matches: Vec<EvalCase> = suite
                .into_iter()
                .filter(|c| c.id.eq_ignore_ascii_case(filter))
                .collect();
            if matches.is_empty() {
                return Err(CoreError::InvalidParams(format!(
                    "unknown eval case '{filter}'"
                )));
            }
            matches
        }
        None => suite,
    };

    let mut results = Vec::with_capacity(selected.len());
    for case in &selected {
        let metrics = run_benchmark_case(case, cfg).await?;
        results.push(metrics);
    }

    Ok(aggregate_report(results))
}

/// Render a clean GitHub-flavored Markdown side-by-side comparison table comparing
/// Model A (`label_a` / `report_a`) against Model B (`label_b` / `report_b`).
pub fn compare_reports_markdown(
    label_a: &str,
    report_a: &EvalSummaryReport,
    label_b: &str,
    report_b: &EvalSummaryReport,
) -> String {
    let esc_a = escape_md_cell(label_a);
    let esc_b = escape_md_cell(label_b);

    let stalls_a: usize = report_a
        .cases
        .iter()
        .map(|c| c.stall_count)
        .fold(0usize, usize::saturating_add);
    let stalls_b: usize = report_b
        .cases
        .iter()
        .map(|c| c.stall_count)
        .fold(0usize, usize::saturating_add);

    let loops_a: usize = report_a
        .cases
        .iter()
        .map(|c| c.loop_breaks)
        .fold(0usize, usize::saturating_add);
    let loops_b: usize = report_b
        .cases
        .iter()
        .map(|c| c.loop_breaks)
        .fold(0usize, usize::saturating_add);

    let pass_delta_pp = report_b.pass_rate_pct - report_a.pass_rate_pct;
    let tokens_delta = format_delta_pct(report_a.total_tokens, report_b.total_tokens);
    let duration_delta = format_delta_pct(report_a.total_duration_ms, report_b.total_duration_ms);
    let stalls_delta = format_signed_isize(stalls_b as isize - stalls_a as isize);
    let loops_delta = format_signed_isize(loops_b as isize - loops_a as isize);

    let mut out = String::new();
    let _ = writeln!(out, "### Model Comparison: {esc_a} vs {esc_b}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "| Metric | {esc_a} | {esc_b} | Delta ({esc_b} vs {esc_a}) |"
    );
    let _ = writeln!(out, "| :--- | ---: | ---: | ---: |");
    let _ = writeln!(
        out,
        "| Pass Rate | {}/{} ({:.1}%) | {}/{} ({:.1}%) | {:+.1} pp |",
        report_a.passed_cases,
        report_a.total_cases,
        report_a.pass_rate_pct,
        report_b.passed_cases,
        report_b.total_cases,
        report_b.pass_rate_pct,
        pass_delta_pp
    );
    let _ = writeln!(
        out,
        "| Total Tokens | {} | {} | {} |",
        report_a.total_tokens, report_b.total_tokens, tokens_delta
    );
    let _ = writeln!(
        out,
        "| Total Duration | {} | {} | {} |",
        format_duration_ms(report_a.total_duration_ms),
        format_duration_ms(report_b.total_duration_ms),
        duration_delta
    );
    let _ = writeln!(out, "| Stalls | {stalls_a} | {stalls_b} | {stalls_delta} |");
    let _ = writeln!(
        out,
        "| Loop Breaks | {loops_a} | {loops_b} | {loops_delta} |"
    );

    // Build ordered union of case IDs across both reports.
    let map_a: HashMap<&str, &EvalMetrics> = report_a
        .cases
        .iter()
        .map(|c| (c.case_id.as_str(), c))
        .collect();
    let map_b: HashMap<&str, &EvalMetrics> = report_b
        .cases
        .iter()
        .map(|c| (c.case_id.as_str(), c))
        .collect();

    let mut ordered_ids: Vec<&str> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for c in &report_a.cases {
        if seen.insert(c.case_id.as_str()) {
            ordered_ids.push(c.case_id.as_str());
        }
    }
    for c in &report_b.cases {
        if seen.insert(c.case_id.as_str()) {
            ordered_ids.push(c.case_id.as_str());
        }
    }

    let _ = writeln!(out);
    let _ = writeln!(out, "#### Per-Case Breakdown");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "| Case | {esc_a} | {esc_b} | Tokens Delta | Duration Delta |"
    );
    let _ = writeln!(out, "| :--- | :---: | :---: | ---: | ---: |");

    for case_id in ordered_ids {
        let esc_case = escape_md_cell(case_id);
        let a = map_a.get(case_id).copied();
        let b = map_b.get(case_id).copied();

        let cell_a = format_case_cell(a);
        let cell_b = format_case_cell(b);
        let tok_delta = match (a, b) {
            (Some(ma), Some(mb)) => format_delta_pct(ma.total_tokens, mb.total_tokens),
            _ => "n/a".to_string(),
        };
        let dur_delta = match (a, b) {
            (Some(ma), Some(mb)) => format_delta_pct(ma.duration_ms, mb.duration_ms),
            _ => "n/a".to_string(),
        };

        let _ = writeln!(
            out,
            "| {esc_case} | {cell_a} | {cell_b} | {tok_delta} | {dur_delta} |"
        );
    }

    out
}

fn drain_bus_events(
    rx: &mut tokio::sync::broadcast::Receiver<fero_protocol::EventEnvelope>,
    session_id: Uuid,
    agent_id: &str,
    stats: &mut LiveBusStats,
) {
    loop {
        match rx.try_recv() {
            Ok(env) => {
                if env.session_id.is_none() || env.session_id == Some(session_id) {
                    stats.observe(session_id, agent_id, &env.event);
                }
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
            Err(_) => break,
        }
    }
}

async fn run_verify_command(
    command: &str,
    workspace_root: &Path,
    timeout: Duration,
) -> std::result::Result<(), String> {
    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-c", command]);
        c
    };

    configure_hidden_tokio_command(&mut cmd);
    set_clean_current_dir_tokio(&mut cmd, workspace_root);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.kill_on_drop(true);

    let output = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| format!("VerifyCommandTimeout({}s): {command}", timeout.as_secs()))?
        .map_err(|err| format!("VerifyCommandSpawnError: {err}"))?;

    if output.status.success() {
        Ok(())
    } else {
        let code = output
            .status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".to_string());
        Err(format!("VerifyCommandFailed(exit={code}): {command}"))
    }
}

fn empty_metrics(case_id: &str, source: String) -> EvalMetrics {
    EvalMetrics {
        case_id: case_id.to_string(),
        source,
        passed: false,
        total_tokens: 0,
        prompt_tokens: 0,
        completion_tokens: 0,
        duration_ms: 0,
        turns: 0,
        tool_calls: 0,
        tool_errors: 0,
        stall_count: 0,
        loop_breaks: 0,
        retries: 0,
        exit_reason: None,
    }
}

fn loop_exit_is_success(reason: &LoopExitReason) -> bool {
    matches!(
        reason,
        LoopExitReason::FinishTaskApproved | LoopExitReason::DirectAnswerComplete
    )
}

fn format_loop_exit_reason(reason: &LoopExitReason) -> String {
    match reason {
        LoopExitReason::FinishTaskApproved => "FinishTaskApproved".to_string(),
        LoopExitReason::DirectAnswerComplete => "DirectAnswerComplete".to_string(),
        LoopExitReason::MaxStepsReached { step, limit, .. } => {
            format!("MaxStepsReached({step}/{limit})")
        }
        LoopExitReason::MaxNudgesReached { nudges, .. } => format!("MaxNudgesReached({nudges})"),
        LoopExitReason::EmptyResponseExhausted => "EmptyResponseExhausted".to_string(),
        LoopExitReason::StreamError { message } => format!("StreamError({message})"),
        LoopExitReason::StreamStallTimeout { timeout_secs, .. } => {
            format!("StreamStallTimeout({timeout_secs}s)")
        }
        LoopExitReason::SoftCutExhausted { attempts } => format!("SoftCutExhausted({attempts})"),
        LoopExitReason::BudgetExceeded => "BudgetExceeded".to_string(),
        LoopExitReason::ToolLoopAborted { file } => match file {
            Some(f) => format!("ToolLoopAborted({f})"),
            None => "ToolLoopAborted".to_string(),
        },
        LoopExitReason::UserCancelled => "UserCancelled".to_string(),
    }
}

fn escape_md_cell(s: &str) -> String {
    s.replace('|', "\\|")
}

fn format_case_cell(metrics: Option<&EvalMetrics>) -> String {
    match metrics {
        Some(m) => {
            let status = if m.passed { "PASS" } else { "FAIL" };
            format!(
                "{status} ({} tok, {})",
                m.total_tokens,
                format_duration_ms(m.duration_ms)
            )
        }
        None => "N/A".to_string(),
    }
}

fn format_delta_pct(baseline: u64, candidate: u64) -> String {
    if baseline == candidate {
        "0.0%".to_string()
    } else if baseline == 0 {
        "n/a".to_string()
    } else {
        let pct = ((candidate as f64 - baseline as f64) / baseline as f64) * 100.0;
        format!("{pct:+.1}%")
    }
}

fn format_signed_isize(delta: isize) -> String {
    if delta == 0 {
        "0".to_string()
    } else {
        format!("{delta:+}")
    }
}

fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.2}s", ms as f64 / 1_000.0)
    } else {
        let total_secs = ms / 1_000;
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        format!("{mins}m {secs:02}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_metrics(
        case_id: &str,
        passed: bool,
        total_tokens: u64,
        duration_ms: u64,
        stall_count: usize,
        loop_breaks: usize,
    ) -> EvalMetrics {
        EvalMetrics {
            case_id: case_id.to_string(),
            source: format!("{case_id}.jsonl"),
            passed,
            total_tokens,
            prompt_tokens: total_tokens / 2,
            completion_tokens: total_tokens - (total_tokens / 2),
            duration_ms,
            turns: 4,
            tool_calls: 6,
            tool_errors: usize::from(!passed),
            stall_count,
            loop_breaks,
            retries: 0,
            exit_reason: Some(if passed { "stop" } else { "StreamStallTimeout" }.to_string()),
        }
    }

    #[test]
    fn eval_run_config_default_values() {
        let cfg = EvalRunConfig::default();
        assert_eq!(cfg.provider, None);
        assert_eq!(cfg.model, None);
        assert_eq!(cfg.case_filter, None);
        assert!(!cfg.mock);
        assert_eq!(cfg.timeout_secs, 180);
    }

    #[test]
    fn compare_reports_markdown_renders_summary_and_per_case_rows() {
        let report_a = aggregate_report(vec![
            sample_metrics("minilink-api", true, 2_000, 4_000, 1, 2),
            sample_metrics("clipvault-fullstack", false, 2_000, 6_000, 2, 1),
        ]);
        let report_b = aggregate_report(vec![
            sample_metrics("minilink-api", true, 1_500, 3_000, 0, 0),
            sample_metrics("clipvault-fullstack", true, 1_500, 5_000, 1, 1),
            sample_metrics("abonelik-takip-sqlite", true, 1_000, 2_000, 0, 0),
        ]);

        let md = compare_reports_markdown("Model-A", &report_a, "Model-B", &report_b);

        // Header & summary columns
        assert!(md.contains("### Model Comparison: Model-A vs Model-B"));
        assert!(md.contains("| Metric | Model-A | Model-B | Delta (Model-B vs Model-A) |"));

        // Pass rate row: 1/2 (50.0%) vs 3/3 (100.0%) -> +50.0 pp
        assert!(md.contains("| Pass Rate | 1/2 (50.0%) | 3/3 (100.0%) | +50.0 pp |"));

        // Total tokens: 4000 vs 4000 -> 0.0%
        assert!(md.contains("| Total Tokens | 4000 | 4000 | 0.0% |"));

        // Total duration: 10.00s vs 10.00s -> 0.0%
        assert!(md.contains("| Total Duration | 10.00s | 10.00s | 0.0% |"));

        // Stalls: 3 vs 1 -> -2; Loop Breaks: 3 vs 1 -> -2
        assert!(md.contains("| Stalls | 3 | 1 | -2 |"));
        assert!(md.contains("| Loop Breaks | 3 | 1 | -2 |"));

        // Per-case header & rows
        assert!(md.contains("| Case | Model-A | Model-B | Tokens Delta | Duration Delta |"));
        assert!(md.contains(
            "| minilink-api | PASS (2000 tok, 4.00s) | PASS (1500 tok, 3.00s) | -25.0% | -25.0% |"
        ));
        assert!(md.contains(
            "| clipvault-fullstack | FAIL (2000 tok, 6.00s) | PASS (1500 tok, 5.00s) | -25.0% | -16.7% |"
        ));
        assert!(md.contains("| abonelik-takip-sqlite | N/A | PASS (1000 tok, 2.00s) | n/a | n/a |"));
    }

    #[test]
    fn compare_reports_markdown_computes_nonzero_token_and_duration_deltas() {
        let report_a = aggregate_report(vec![sample_metrics(
            "minilink-api",
            true,
            4_000,
            10_000,
            0,
            0,
        )]);
        let report_b = aggregate_report(vec![sample_metrics(
            "minilink-api",
            true,
            3_000,
            8_000,
            0,
            0,
        )]);

        let md = compare_reports_markdown("gpt-4o", &report_a, "claude-sonnet", &report_b);

        assert!(md.contains("| Total Tokens | 4000 | 3000 | -25.0% |"));
        assert!(md.contains("| Total Duration | 10.00s | 8.00s | -20.0% |"));
        assert!(md.contains("| Stalls | 0 | 0 | 0 |"));
        assert!(md.contains("| Loop Breaks | 0 | 0 | 0 |"));
    }
}
