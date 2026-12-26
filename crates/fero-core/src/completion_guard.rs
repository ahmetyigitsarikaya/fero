//! Completion Guard v2:
//! - `FileMutationLedger`: tracks mutated workspace-relative paths, temp/helper files,
//!   test execution history, and dirty-after-test state.
//! - `detect_incomplete_intent`: catches mid-work intent phrases when no tool call was made.
//! - `evaluate_verification_gate`: deterministic pre-completion verification gate covering
//!   checklist integrity, syntax checks, dirty-after-test guard, temp garbage cleanup,
//!   and active background task checks.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

use fero_protocol::{
    TaskChecklistItem, TerminalTaskInfo, TerminalTaskStatus, VerificationCheckItem,
    VerificationGateResult,
};
use serde::{Deserialize, Serialize};

use crate::process_util::{configure_hidden_std_command, set_clean_current_dir_std};

/// Record of the most recent test/verification command executed during a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestRunRecord {
    pub command: String,
    pub exit_code: i32,
    pub timestamp_seq: u64,
}

/// Tracks file mutations, temporary helper scripts, and test-run freshness within a session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMutationLedger {
    pub mutated_paths: BTreeSet<String>,
    pub temp_helper_files: BTreeSet<String>,
    pub last_test_run: Option<TestRunRecord>,
    pub mutated_after_last_test: bool,
    next_seq: u64,
}

impl FileMutationLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a created or modified workspace-relative file path.
    pub fn record_mutation(&mut self, rel_path: &str) {
        let normalized = normalize_rel_path(rel_path);
        if normalized.is_empty() {
            return;
        }
        if is_temp_helper_file(&normalized) {
            self.temp_helper_files.insert(normalized.clone());
        }
        self.mutated_paths.insert(normalized);
        if self.last_test_run.is_some() {
            self.mutated_after_last_test = true;
        }
    }

    /// Record a test or verification command execution and clear `mutated_after_last_test`.
    pub fn record_test_run(&mut self, command: impl Into<String>, exit_code: i32) {
        self.next_seq = self.next_seq.saturating_add(1);
        self.last_test_run = Some(TestRunRecord {
            command: command.into(),
            exit_code,
            timestamp_seq: self.next_seq,
        });
        self.mutated_after_last_test = false;
    }

    /// Return all tracked mutated paths in deterministic sorted order.
    pub fn mutated_files(&self) -> Vec<String> {
        self.mutated_paths.iter().cloned().collect()
    }

    /// Return all tracked temp/helper paths in deterministic sorted order.
    pub fn temp_files(&self) -> Vec<String> {
        self.temp_helper_files.iter().cloned().collect()
    }
}

fn normalize_rel_path(path: &str) -> String {
    let replaced = path.trim().replace('\\', "/");
    replaced.strip_prefix("./").unwrap_or(&replaced).to_string()
}

/// Returns `true` if the path's filename matches temporary/helper patterns:
/// `fix*.py`, `patch*.py`, `tmp_*`, `debug_*`.
pub fn is_temp_helper_file(rel_path: &str) -> bool {
    let file_name = Path::new(rel_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if file_name.is_empty() {
        return false;
    }

    (file_name.starts_with("fix") && file_name.ends_with(".py"))
        || (file_name.starts_with("patch") && file_name.ends_with(".py"))
        || file_name.starts_with("tmp_")
        || file_name.starts_with("debug_")
}

const INCOMPLETE_INTENT_PHRASES: &[&str] = &[
    "let me",
    "now i'll",
    "now i will",
    "now let me",
    "actually, let me",
    "i'll now",
    "next, i'll",
    "i need to check",
    "let's check",
    "şimdi",
    "devam edeceğim",
    "düzgün devam ediyorum",
    "devam ediyorum",
    "oluşturuyorum",
    "yazıyorum",
    "paralel olarak",
    "kontrol edeyim",
    "bakayım",
];

/// Detect mid-work intent phrases when the assistant ended a turn without issuing any tool call.
/// Returns the matched phrase if the response looks like an interrupted plan rather than a final answer.
pub fn detect_incomplete_intent(text: &str) -> Option<&'static str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Normalize Turkish 'İ' cleanly so lowercase matches "şimdi", "kontrol edeyim", etc.
    let lower = trimmed.replace('İ', "i").to_lowercase();
    for line in lower.lines().rev() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        for &phrase in INCOMPLETE_INTENT_PHRASES {
            if line.starts_with(phrase)
                || line.contains(&format!(". {phrase}"))
                || line.contains(&format!(": {phrase}"))
                || line.contains(&format!(", {phrase}"))
                || line.ends_with(phrase)
            {
                return Some(phrase);
            }
        }
    }

    None
}

/// Evaluate all mandatory pre-completion verification checks against the workspace,
/// checklist, mutation ledger, and active background tasks.
pub fn evaluate_verification_gate(
    workspace: &Path,
    checklist: &[TaskChecklistItem],
    ledger: &FileMutationLedger,
    active_bg_tasks: &[TerminalTaskInfo],
    _verified_commands: &[String],
) -> VerificationGateResult {
    let checks = vec![
        check_checklist_integrity(checklist),
        check_mutated_files_syntax(workspace, ledger),
        check_dirty_after_test(ledger),
        check_temp_garbage_files(workspace, ledger),
        check_active_background_tasks(active_bg_tasks),
    ];

    let failed: Vec<&VerificationCheckItem> = checks.iter().filter(|c| !c.passed).collect();
    let passed = failed.is_empty();
    let summary = if passed {
        format!("All {} verification checks passed.", checks.len())
    } else {
        let names: Vec<&str> = failed.iter().map(|c| c.name.as_str()).collect();
        format!(
            "{} of {} verification checks failed: {}",
            failed.len(),
            checks.len(),
            names.join(", ")
        )
    };

    VerificationGateResult {
        passed,
        summary,
        checks,
    }
}

fn check_checklist_integrity(checklist: &[TaskChecklistItem]) -> VerificationCheckItem {
    let incomplete: Vec<String> = checklist
        .iter()
        .filter(|item| {
            matches!(
                item.status.trim().to_ascii_lowercase().as_str(),
                "pending" | "in_progress" | "in-progress"
            )
        })
        .map(|item| format!("{} ({} - {})", item.id, item.title, item.status))
        .collect();

    if incomplete.is_empty() {
        VerificationCheckItem {
            name: "checklist_integrity".to_string(),
            passed: true,
            detail: "No pending or in_progress checklist items.".to_string(),
        }
    } else {
        VerificationCheckItem {
            name: "checklist_integrity".to_string(),
            passed: false,
            detail: format!(
                "Incomplete checklist items remain: {}",
                incomplete.join("; ")
            ),
        }
    }
}

fn check_mutated_files_syntax(
    workspace: &Path,
    ledger: &FileMutationLedger,
) -> VerificationCheckItem {
    let mut errors: Vec<String> = Vec::new();
    let mut checked_count = 0usize;
    let mut has_rust_mutations = false;

    for rel_path in &ledger.mutated_paths {
        let full_path = workspace.join(rel_path);
        if !full_path.is_file() {
            continue;
        }
        let ext = full_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();

        match ext.as_str() {
            "json" => {
                checked_count += 1;
                match std::fs::read_to_string(&full_path) {
                    Ok(content) => {
                        if let Err(err) = serde_json::from_str::<serde_json::Value>(&content) {
                            errors.push(format!("{rel_path}: invalid JSON ({err})"));
                        }
                    }
                    Err(err) => {
                        errors.push(format!("{rel_path}: failed to read file ({err})"));
                    }
                }
            }
            "js" | "mjs" | "cjs" => {
                if let Some(err) =
                    run_hidden_syntax_check(workspace, "node", &["--check", rel_path])
                {
                    checked_count += 1;
                    errors.push(format!("{rel_path}: {err}"));
                } else {
                    checked_count += 1;
                }
            }
            "py" => {
                let py_err = run_hidden_syntax_check_with_fallback(
                    workspace,
                    &["python", "python3"],
                    &["-m", "py_compile", rel_path],
                );
                checked_count += 1;
                if let Some(err) = py_err {
                    errors.push(format!("{rel_path}: {err}"));
                }
            }
            "rs" => {
                has_rust_mutations = true;
            }
            _ => {}
        }
    }

    if has_rust_mutations && workspace.join("Cargo.toml").is_file() {
        checked_count += 1;
        if let Some(err) =
            run_hidden_syntax_check(workspace, "cargo", &["check", "--message-format=short"])
        {
            errors.push(format!("cargo check: {err}"));
        }
    }

    if errors.is_empty() {
        VerificationCheckItem {
            name: "syntax_check".to_string(),
            passed: true,
            detail: format!("Syntax check passed ({checked_count} target(s) verified)."),
        }
    } else {
        VerificationCheckItem {
            name: "syntax_check".to_string(),
            passed: false,
            detail: errors.join("; "),
        }
    }
}

fn run_hidden_syntax_check(workspace: &Path, program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    configure_hidden_std_command(&mut cmd);
    set_clean_current_dir_std(&mut cmd, workspace);

    match cmd.output() {
        Ok(output) if output.status.success() => None,
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let msg = if !stderr.is_empty() { stderr } else { stdout };
            Some(if msg.is_empty() {
                format!("{program} exited with status {}", output.status)
            } else {
                msg
            })
        }
        Err(err) if err.kind() == ErrorKind::NotFound => None, // tool not installed; skip gracefully
        Err(err) => Some(format!("failed to spawn {program}: {err}")),
    }
}

fn run_hidden_syntax_check_with_fallback(
    workspace: &Path,
    programs: &[&str],
    args: &[&str],
) -> Option<String> {
    for &program in programs {
        let mut cmd = Command::new(program);
        cmd.args(args);
        configure_hidden_std_command(&mut cmd);
        set_clean_current_dir_std(&mut cmd, workspace);

        match cmd.output() {
            Ok(output) if output.status.success() => return None,
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let msg = if !stderr.is_empty() { stderr } else { stdout };
                return Some(if msg.is_empty() {
                    format!("{program} exited with status {}", output.status)
                } else {
                    msg
                });
            }
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => return Some(format!("failed to spawn {program}: {err}")),
        }
    }
    None
}

fn check_dirty_after_test(ledger: &FileMutationLedger) -> VerificationCheckItem {
    match &ledger.last_test_run {
        None => VerificationCheckItem {
            name: "dirty_after_test".to_string(),
            passed: true,
            detail: "No prior test run recorded.".to_string(),
        },
        Some(run) if run.exit_code != 0 => VerificationCheckItem {
            name: "dirty_after_test".to_string(),
            passed: false,
            detail: format!(
                "Last test run `{}` failed with exit code {}.",
                run.command, run.exit_code
            ),
        },
        Some(run) if ledger.mutated_after_last_test => VerificationCheckItem {
            name: "dirty_after_test".to_string(),
            passed: false,
            detail: format!(
                "Files were mutated after last passing test run `{}`; re-run verification.",
                run.command
            ),
        },
        Some(run) => VerificationCheckItem {
            name: "dirty_after_test".to_string(),
            passed: true,
            detail: format!(
                "Last test run `{}` passed (exit 0) with no subsequent mutations.",
                run.command
            ),
        },
    }
}

fn check_temp_garbage_files(
    workspace: &Path,
    ledger: &FileMutationLedger,
) -> VerificationCheckItem {
    let mut lingering: Vec<String> = Vec::new();
    let candidates: BTreeSet<String> = ledger
        .temp_helper_files
        .iter()
        .chain(
            ledger
                .mutated_paths
                .iter()
                .filter(|p| is_temp_helper_file(p)),
        )
        .cloned()
        .collect();

    for rel_path in candidates {
        if workspace.join(&rel_path).exists() {
            lingering.push(rel_path);
        }
    }

    if lingering.is_empty() {
        VerificationCheckItem {
            name: "temp_garbage_files".to_string(),
            passed: true,
            detail: "No temporary helper files remain on disk.".to_string(),
        }
    } else {
        VerificationCheckItem {
            name: "temp_garbage_files".to_string(),
            passed: false,
            detail: format!(
                "Temporary helper files still exist on disk and must be deleted: {}",
                lingering.join(", ")
            ),
        }
    }
}

fn check_active_background_tasks(active_bg_tasks: &[TerminalTaskInfo]) -> VerificationCheckItem {
    let running: Vec<String> = active_bg_tasks
        .iter()
        .filter(|task| task.status == TerminalTaskStatus::Running)
        .map(|task| format!("{} (`{}`)", task.task_id, task.command))
        .collect();

    if running.is_empty() {
        VerificationCheckItem {
            name: "active_background_tasks".to_string(),
            passed: true,
            detail: "No active background tasks running.".to_string(),
        }
    } else {
        VerificationCheckItem {
            name: "active_background_tasks".to_string(),
            passed: false,
            detail: format!(
                "Background processes are still running and should be stopped before finishing: {}",
                running.join(", ")
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use uuid::Uuid;

    fn node_available() -> bool {
        let mut cmd = Command::new("node");
        cmd.arg("--version");
        configure_hidden_std_command(&mut cmd);
        cmd.output().map(|o| o.status.success()).unwrap_or(false)
    }

    #[test]
    fn detect_incomplete_intent_catches_mid_work_phrases() {
        assert_eq!(
            detect_incomplete_intent("I found the root cause. Let me inspect the handler."),
            Some("let me")
        );
        assert_eq!(
            detect_incomplete_intent("Now I'll update the database schema."),
            Some("now i'll")
        );
        assert_eq!(
            detect_incomplete_intent("Şimdi testleri çalıştırayım."),
            Some("şimdi")
        );
        assert_eq!(
            detect_incomplete_intent("Devam edeceğim."),
            Some("devam edeceğim")
        );
        assert_eq!(
            detect_incomplete_intent("All tests passed and the fix is complete."),
            None
        );
    }

    #[test]
    fn gate_rejects_broken_json_and_broken_js() {
        let dir = tempdir().unwrap();
        let json_path = dir.path().join("broken.json");
        std::fs::write(&json_path, "{\"a\": 1,}").unwrap();

        let mut ledger = FileMutationLedger::new();
        ledger.record_mutation("broken.json");

        if node_available() {
            let js_path = dir.path().join("broken.js");
            std::fs::write(&js_path, "function foo( { return 1; }").unwrap();
            ledger.record_mutation("broken.js");
        }

        let res = evaluate_verification_gate(dir.path(), &[], &ledger, &[], &[]);
        assert!(!res.passed);
        let syntax = res
            .checks
            .iter()
            .find(|c| c.name == "syntax_check")
            .unwrap();
        assert!(!syntax.passed);
        assert!(syntax.detail.contains("broken.json"));
        if node_available() {
            assert!(syntax.detail.contains("broken.js"));
        }
    }

    #[test]
    fn gate_rejects_dirty_after_test() {
        let dir = tempdir().unwrap();
        let mut ledger = FileMutationLedger::new();
        ledger.record_test_run("cargo test", 0);
        ledger.record_mutation("src/lib.rs");

        let res = evaluate_verification_gate(dir.path(), &[], &ledger, &[], &[]);
        assert!(!res.passed);
        let dirty = res
            .checks
            .iter()
            .find(|c| c.name == "dirty_after_test")
            .unwrap();
        assert!(!dirty.passed);
        assert!(dirty.detail.contains("mutated after last passing test run"));
    }

    #[test]
    fn gate_rejects_lingering_temp_fix_script() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("fix_bug.py"), "print('hi')\n").unwrap();

        let mut ledger = FileMutationLedger::new();
        ledger.record_mutation("fix_bug.py");

        let res = evaluate_verification_gate(dir.path(), &[], &ledger, &[], &[]);
        assert!(!res.passed);
        let temp_check = res
            .checks
            .iter()
            .find(|c| c.name == "temp_garbage_files")
            .unwrap();
        assert!(!temp_check.passed);
        assert!(temp_check.detail.contains("fix_bug.py"));
    }

    #[test]
    fn gate_rejects_pending_checklist_items() {
        let dir = tempdir().unwrap();
        let checklist = vec![
            TaskChecklistItem {
                id: "1".into(),
                title: "Implement parser".into(),
                status: "completed".into(),
            },
            TaskChecklistItem {
                id: "2".into(),
                title: "Run integration tests".into(),
                status: "pending".into(),
            },
        ];

        let res = evaluate_verification_gate(
            dir.path(),
            &checklist,
            &FileMutationLedger::new(),
            &[],
            &[],
        );
        assert!(!res.passed);
        let cl = res
            .checks
            .iter()
            .find(|c| c.name == "checklist_integrity")
            .unwrap();
        assert!(!cl.passed);
        assert!(cl.detail.contains("Run integration tests"));
    }

    #[test]
    fn gate_rejects_running_background_tasks() {
        let dir = tempdir().unwrap();
        let bg = vec![TerminalTaskInfo {
            task_id: "bg_1".into(),
            session_id: Uuid::nil(),
            origin_agent_id: None,
            command: "npm run dev".into(),
            cwd: ".".into(),
            status: TerminalTaskStatus::Running,
            exit_code: None,
            pid: Some(1234),
            started_at: "2026-01-01T00:00:00Z".into(),
            ended_at: None,
            duration_ms: 100,
            line_count: 10,
            is_background: true,
        }];

        let res = evaluate_verification_gate(dir.path(), &[], &FileMutationLedger::new(), &bg, &[]);
        assert!(!res.passed);
        let bg_check = res
            .checks
            .iter()
            .find(|c| c.name == "active_background_tasks")
            .unwrap();
        assert!(!bg_check.passed);
        assert!(bg_check.detail.contains("bg_1"));
    }

    #[test]
    fn gate_clean_pass_when_all_checks_satisfied() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("config.json"), "{\"ok\": true}").unwrap();

        let mut ledger = FileMutationLedger::new();
        ledger.record_mutation("config.json");
        ledger.record_mutation("fix_bug.py"); // deleted before finishing
        ledger.record_test_run("cargo test", 0);

        let checklist = vec![TaskChecklistItem {
            id: "1".into(),
            title: "Update config".into(),
            status: "completed".into(),
        }];

        let res = evaluate_verification_gate(dir.path(), &checklist, &ledger, &[], &[]);
        assert!(res.passed, "expected clean pass, got: {:?}", res);
        assert!(res.checks.iter().all(|c| c.passed));
    }
}
