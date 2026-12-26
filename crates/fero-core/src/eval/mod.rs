//! Golden trace replay and benchmark evaluation harness for Fero.
//!
//! Parses structured JSONL telemetry logs (`.fero/state/logs/fero-*.jsonl`),
//! aggregates token/latency/resilience metrics without panicking on malformed
//! lines, and renders Markdown scorecards for offline regression tracking.

pub mod runner;

use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::Result;

/// A single reproducible benchmark case in the Fero evaluation suite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalCase {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub expected_files: Vec<String>,
    pub verify_command: Option<String>,
}

/// Aggregated execution and resilience metrics extracted from a benchmark run or JSONL trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalMetrics {
    pub case_id: String,
    pub source: String,
    pub passed: bool,
    pub total_tokens: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub duration_ms: u64,
    pub turns: usize,
    pub tool_calls: usize,
    pub tool_errors: usize,
    pub stall_count: usize,
    pub loop_breaks: usize,
    pub retries: usize,
    pub exit_reason: Option<String>,
}

/// Roll-up summary report across one or more evaluated cases.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvalSummaryReport {
    pub generated_at: String,
    pub total_cases: usize,
    pub passed_cases: usize,
    pub pass_rate_pct: f64,
    pub total_tokens: u64,
    pub total_duration_ms: u64,
    pub cases: Vec<EvalMetrics>,
}

/// Tolerant deserialization view of a single Fero structured JSONL log line.
#[derive(Debug, Deserialize)]
struct RawTraceRecord {
    #[serde(default)]
    level: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    extra: Option<Value>,
}

/// Returns the built-in Fero benchmark suite covering backend API, full-stack,
/// and SQLite-backed Turkish domain workflows.
pub fn builtin_benchmark_suite() -> Vec<EvalCase> {
    vec![
        EvalCase {
            id: "minilink-api".to_string(),
            title: "MiniLink URL Shortener REST API".to_string(),
            prompt: "Build a lightweight URL shortener REST API in Node.js (zero native dependencies) with POST /api/shorten, GET /:code redirect, GET /api/stats/:code click counter, and GET /health. Persist links to a JSON file atomically and include automated tests using node:test.".to_string(),
            expected_files: vec![
                "package.json".to_string(),
                "src/server.js".to_string(),
                "src/store.js".to_string(),
                "tests/api.test.js".to_string(),
            ],
            verify_command: Some("node --test".to_string()),
        },
        EvalCase {
            id: "clipvault-fullstack".to_string(),
            title: "ClipVault Full-Stack Snippet Manager".to_string(),
            prompt: "Build a full-stack code snippet and clipboard vault web app with a Node.js HTTP API (CRUD, tag filtering, full-text search) and a clean responsive HTML/CSS/JS frontend under public/. Include integration tests covering API CRUD and search.".to_string(),
            expected_files: vec![
                "package.json".to_string(),
                "server.js".to_string(),
                "public/index.html".to_string(),
                "public/app.js".to_string(),
                "tests/vault.test.js".to_string(),
            ],
            verify_command: Some("node --test".to_string()),
        },
        EvalCase {
            id: "abonelik-takip-sqlite".to_string(),
            title: "Abonelik Takip (SQLite Subscription Tracker)".to_string(),
            prompt: "Python ve yerleşik sqlite3 kullanarak aylık/yıllık abonelikleri takip eden, toplam aylık maliyeti ve yaklaşan yenileme tarihlerini hesaplayan bir abonelik takip uygulaması (CLI + web/API) geliştir. CRUD, yenileme hesabı ve maliyet özetini doğrulayan pytest testlerini ekle.".to_string(),
            expected_files: vec![
                "app.py".to_string(),
                "db.py".to_string(),
                "tests/test_subscriptions.py".to_string(),
            ],
            verify_command: Some("pytest -q".to_string()),
        },
    ]
}

/// Replay a Fero structured JSONL log file (such as `.fero/state/logs/fero-YYYY-MM-DD.jsonl`)
/// and aggregate token usage, turn latency, tool calls/errors, stalls, loop breaks, and retries.
///
/// Malformed or blank lines are skipped gracefully without failing the replay.
pub fn replay_jsonl_trace(path: &Path) -> Result<EvalMetrics> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);

    let case_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown-trace")
        .to_string();
    let source = path.display().to_string();

    let mut prompt_tokens: u64 = 0;
    let mut completion_tokens: u64 = 0;
    let mut duration_ms: u64 = 0;
    let mut turns: usize = 0;
    let mut tool_calls: usize = 0;
    let mut tool_errors: usize = 0;
    let mut stall_count: usize = 0;
    let mut loop_breaks: usize = 0;
    let mut retries: usize = 0;
    let mut explicit_exit_reason: Option<String> = None;
    let mut last_finish_reason: Option<String> = None;
    let mut had_panic = false;

    for line_res in reader.lines() {
        let Ok(line) = line_res else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(rec) = serde_json::from_str::<RawTraceRecord>(trimmed) else {
            continue;
        };

        let target = rec.target.trim();
        let target_lc = target.to_ascii_lowercase();
        let level_lc = rec.level.trim().to_ascii_lowercase();
        let msg_lc = rec.message.to_ascii_lowercase();
        let extra = rec.extra.as_ref();

        if target_lc.ends_with("::panic") {
            had_panic = true;
            explicit_exit_reason = Some(rec.message.clone());
            continue;
        }

        match target {
            "llm::turn" => {
                turns = turns.saturating_add(1);
                let p_tok = extra_u64(extra, "prompt_tokens").unwrap_or(0);
                let c_tok = extra_u64(extra, "completion_tokens").unwrap_or(0);
                prompt_tokens = prompt_tokens.saturating_add(p_tok);
                completion_tokens = completion_tokens.saturating_add(c_tok);

                let turn_dur = rec
                    .duration_ms
                    .or_else(|| extra_u64(extra, "duration_ms"))
                    .unwrap_or(0);
                duration_ms = duration_ms.saturating_add(turn_dur);

                if let Some(reason) = extra_str(extra, "finish_reason") {
                    last_finish_reason = Some(reason.to_string());
                }
            }
            "llm::think_loop_aborted" => {
                loop_breaks = loop_breaks.saturating_add(1);
            }
            "agent::auto_continue" | "swarm::failover" => {
                retries = retries.saturating_add(1);
            }
            "tool::call" | "tool::exec" | "tool::result" | "agent::tool_call" | "agent::tool" => {
                tool_calls = tool_calls.saturating_add(1);
                if record_indicates_tool_error(&level_lc, extra) {
                    tool_errors = tool_errors.saturating_add(1);
                }
            }
            "tool::error" | "agent::tool_error" => {
                tool_calls = tool_calls.saturating_add(1);
                tool_errors = tool_errors.saturating_add(1);
            }
            "agent::exit" | "agent::loop_exit" | "loop::exit" => {
                let reason = extra_str(extra, "exit_reason")
                    .or_else(|| extra_str(extra, "reason"))
                    .map(ToOwned::to_owned)
                    .or_else(|| {
                        let m = rec.message.trim();
                        (!m.is_empty()).then(|| m.to_string())
                    });
                if reason.is_some() {
                    explicit_exit_reason = reason;
                }
            }
            _ => {
                if is_stall_record(&target_lc, &level_lc, &msg_lc) {
                    stall_count = stall_count.saturating_add(1);
                } else if target_lc.contains("loop_breaker") || target_lc.contains("think_loop") {
                    loop_breaks = loop_breaks.saturating_add(1);
                } else if target_lc.starts_with("tool::") {
                    tool_calls = tool_calls.saturating_add(1);
                    if record_indicates_tool_error(&level_lc, extra) {
                        tool_errors = tool_errors.saturating_add(1);
                    }
                } else if target_lc == "swarm::subagent" {
                    explicit_exit_reason = extra_str(extra, "status")
                        .map(ToOwned::to_owned)
                        .or(explicit_exit_reason);
                }
            }
        }

        // Also catch exit_reason embedded in extra metadata on any record if not yet set.
        if explicit_exit_reason.is_none() {
            explicit_exit_reason = extra_str(extra, "exit_reason").map(ToOwned::to_owned);
        }
    }

    let total_tokens = prompt_tokens.saturating_add(completion_tokens);
    let exit_reason = explicit_exit_reason.or(last_finish_reason);
    let passed = turns > 0 && !had_panic && !exit_reason_is_failure(exit_reason.as_deref());

    Ok(EvalMetrics {
        case_id,
        source,
        passed,
        total_tokens,
        prompt_tokens,
        completion_tokens,
        duration_ms,
        turns,
        tool_calls,
        tool_errors,
        stall_count,
        loop_breaks,
        retries,
        exit_reason,
    })
}

/// Aggregate per-case `EvalMetrics` into an `EvalSummaryReport`.
pub fn aggregate_report(cases: Vec<EvalMetrics>) -> EvalSummaryReport {
    let total_cases = cases.len();
    let passed_cases = cases.iter().filter(|c| c.passed).count();
    let pass_rate_pct = if total_cases == 0 {
        0.0
    } else {
        (passed_cases as f64 / total_cases as f64) * 100.0
    };
    let total_tokens = cases
        .iter()
        .map(|c| c.total_tokens)
        .fold(0u64, u64::saturating_add);
    let total_duration_ms = cases
        .iter()
        .map(|c| c.duration_ms)
        .fold(0u64, u64::saturating_add);

    EvalSummaryReport {
        generated_at: Utc::now().to_rfc3339(),
        total_cases,
        passed_cases,
        pass_rate_pct,
        total_tokens,
        total_duration_ms,
        cases,
    }
}

/// Render an `EvalSummaryReport` as a crisp GitHub-flavored Markdown scorecard table.
pub fn format_markdown_table(report: &EvalSummaryReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "| Case | Status | Turns | Tokens | Duration | Stalls | Loops | Retries |"
    );
    let _ = writeln!(
        out,
        "| :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: |"
    );

    for case in &report.cases {
        let escaped_id = case.case_id.replace('|', "\\|");
        let status = if case.passed { "PASS" } else { "FAIL" };
        let duration = format_duration_ms(case.duration_ms);
        let _ = writeln!(
            out,
            "| {escaped_id} | {status} | {} | {} | {duration} | {} | {} | {} |",
            case.turns, case.total_tokens, case.stall_count, case.loop_breaks, case.retries
        );
    }

    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "**Summary:** {}/{} passed ({:.1}%) | Total tokens: {} | Total duration: {}",
        report.passed_cases,
        report.total_cases,
        report.pass_rate_pct,
        report.total_tokens,
        format_duration_ms(report.total_duration_ms),
    );
    out
}

fn extra_u64(extra: Option<&Value>, key: &str) -> Option<u64> {
    extra.and_then(|v| v.get(key)).and_then(Value::as_u64)
}

fn extra_str<'a>(extra: Option<&'a Value>, key: &str) -> Option<&'a str> {
    extra
        .and_then(|v| v.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn is_stall_record(target_lc: &str, level_lc: &str, msg_lc: &str) -> bool {
    if target_lc.contains("stall") {
        return true;
    }
    let is_warn_or_err = matches!(level_lc, "warn" | "warning" | "error" | "");
    is_warn_or_err
        && (msg_lc.contains("stream stalled")
            || msg_lc.contains("streamstalltimeout")
            || (msg_lc.contains("stall") && msg_lc.contains("timeout")))
}

fn record_indicates_tool_error(level_lc: &str, extra: Option<&Value>) -> bool {
    if level_lc == "error" {
        return true;
    }
    let Some(obj) = extra.and_then(Value::as_object) else {
        return false;
    };
    if obj.get("is_error").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    if obj.get("ok").and_then(Value::as_bool) == Some(false) {
        return true;
    }
    if obj.get("success").and_then(Value::as_bool) == Some(false) {
        return true;
    }
    if obj
        .get("exit_code")
        .and_then(Value::as_i64)
        .is_some_and(|code| code != 0)
    {
        return true;
    }
    false
}

fn exit_reason_is_failure(reason: Option<&str>) -> bool {
    let Some(raw) = reason else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    let failure_markers = [
        "error",
        "fail",
        "timeout",
        "stall",
        "abort",
        "panic",
        "max_turns",
        "maxturns",
        "cancelled",
        "canceled",
    ];
    failure_markers.iter().any(|m| lower.contains(m))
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
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn builtin_suite_contains_expected_three_cases() {
        let suite = builtin_benchmark_suite();
        assert_eq!(suite.len(), 3);
        let ids: Vec<&str> = suite.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "minilink-api",
                "clipvault-fullstack",
                "abonelik-takip-sqlite"
            ]
        );
        for case in &suite {
            assert!(!case.title.is_empty());
            assert!(!case.prompt.is_empty());
            assert!(!case.expected_files.is_empty());
            assert!(case.verify_command.is_some());
        }
    }

    #[test]
    fn replay_jsonl_trace_aggregates_metrics_and_skips_malformed_lines() {
        let tmp = TempDir::new().expect("create tempdir");
        let trace_path = tmp.path().join("minilink-api.jsonl");

        let lines = [
            // Turn 1
            r#"{"timestamp":"2026-12-25T20:00:01Z","level":"info","target":"llm::turn","message":"turn completed","duration_ms":1250,"extra":{"prompt_tokens":1200,"completion_tokens":350,"finish_reason":"tool_calls"}}"#,
            // Tool call ok
            r#"{"timestamp":"2026-12-25T20:00:02Z","level":"info","target":"tool::call","message":"write_file src/server.js","extra":{"ok":true}}"#,
            // Malformed JSON line — must be ignored cleanly
            r#"{"timestamp":"2026-12-25T20:00:02Z", BROKEN JSON LINE"#,
            // Blank line
            "",
            // Tool call error
            r#"{"timestamp":"2026-12-25T20:00:03Z","level":"warn","target":"tool::result","message":"run_shell failed","extra":{"exit_code":1}}"#,
            // Stream stall warning
            r#"{"timestamp":"2026-12-25T20:00:04Z","level":"warn","target":"agent::log","message":"Stream stalled after 30s (attempt 1/2, active_tool=true)"}"#,
            // Think loop aborted
            r#"{"timestamp":"2026-12-25T20:00:05Z","level":"warn","target":"llm::think_loop_aborted","message":"Soft-cut streaming repetition/budget (thinking): repeated_ngram","duration_ms":800}"#,
            // Auto-continue retry
            r#"{"timestamp":"2026-12-25T20:00:06Z","level":"info","target":"agent::auto_continue","message":"Action-Force NarrationWithoutTool recovery (1/3)","extra":{"reason":"narration"}}"#,
            // Turn 2
            r#"{"timestamp":"2026-12-25T20:00:08Z","level":"info","target":"llm::turn","message":"turn completed","duration_ms":950,"extra":{"prompt_tokens":1800,"completion_tokens":450,"finish_reason":"stop"}}"#,
        ];

        fs::write(&trace_path, lines.join("\n")).expect("write trace");

        let metrics = replay_jsonl_trace(&trace_path).expect("replay trace");
        assert_eq!(metrics.case_id, "minilink-api");
        assert!(metrics.passed);
        assert_eq!(metrics.turns, 2);
        assert_eq!(metrics.prompt_tokens, 3000);
        assert_eq!(metrics.completion_tokens, 800);
        assert_eq!(metrics.total_tokens, 3800);
        assert_eq!(metrics.duration_ms, 2200);
        assert_eq!(metrics.tool_calls, 2);
        assert_eq!(metrics.tool_errors, 1);
        assert_eq!(metrics.stall_count, 1);
        assert_eq!(metrics.loop_breaks, 1);
        assert_eq!(metrics.retries, 1);
        assert_eq!(metrics.exit_reason.as_deref(), Some("stop"));

        let report = aggregate_report(vec![metrics]);
        assert_eq!(report.total_cases, 1);
        assert_eq!(report.passed_cases, 1);
        assert!((report.pass_rate_pct - 100.0).abs() < f64::EPSILON);
        assert_eq!(report.total_tokens, 3800);
        assert_eq!(report.total_duration_ms, 2200);

        let md = format_markdown_table(&report);
        assert!(
            md.contains("| Case | Status | Turns | Tokens | Duration | Stalls | Loops | Retries |")
        );
        assert!(md.contains("| minilink-api | PASS | 2 | 3800 | 2.20s | 1 | 1 | 1 |"));
        assert!(md.contains("**Summary:** 1/1 passed (100.0%)"));
    }

    #[test]
    fn replay_marks_failed_on_stream_stall_exit_or_empty_trace() {
        let tmp = TempDir::new().expect("create tempdir");

        let failed_path = tmp.path().join("stalled-case.jsonl");
        let failed_lines = [
            r#"{"timestamp":"2026-12-25T20:00:01Z","level":"info","target":"llm::turn","message":"turn completed","duration_ms":500,"extra":{"prompt_tokens":100,"completion_tokens":20}}"#,
            r#"{"timestamp":"2026-12-25T20:00:02Z","level":"error","target":"agent::loop_exit","message":"StreamStallTimeout","extra":{"exit_reason":"StreamStallTimeout"}}"#,
        ];
        fs::write(&failed_path, failed_lines.join("\n")).expect("write failed trace");
        let failed = replay_jsonl_trace(&failed_path).expect("replay failed trace");
        assert!(!failed.passed);
        assert_eq!(failed.exit_reason.as_deref(), Some("StreamStallTimeout"));

        let empty_path = tmp.path().join("empty-case.jsonl");
        fs::write(&empty_path, "not valid json\n\n").expect("write empty trace");
        let empty = replay_jsonl_trace(&empty_path).expect("replay empty trace");
        assert!(!empty.passed);
        assert_eq!(empty.turns, 0);
        assert_eq!(empty.total_tokens, 0);

        let report = aggregate_report(vec![failed, empty]);
        assert_eq!(report.total_cases, 2);
        assert_eq!(report.passed_cases, 0);
        assert!((report.pass_rate_pct - 0.0).abs() < f64::EPSILON);
    }
}
