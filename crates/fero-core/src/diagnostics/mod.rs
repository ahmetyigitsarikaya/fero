//! Instant file diagnostics engine and lightweight LSP protocol bridge.

pub mod lsp;
pub mod lsp_client;

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::process_util::{configure_hidden_tokio_command, set_clean_current_dir_tokio};

/// Maximum time any external checker subprocess is allowed to run.
const CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// Maximum character length kept for fallback raw stderr messages.
const MAX_FALLBACK_MSG_LEN: usize = 2_000;

/// Severity level for an individual diagnostic finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}

/// A single diagnostic reported for a source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticItem {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub severity: DiagnosticSeverity,
    pub code: Option<String>,
    pub message: String,
}

/// Summary report returned after checking a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticReport {
    pub file: String,
    pub checker: String,
    pub duration_ms: u64,
    pub ok: bool,
    pub diagnostics: Vec<DiagnosticItem>,
}

/// Stateless instant file diagnostics dispatcher.
#[derive(Debug, Default, Clone, Copy)]
pub struct DiagnosticsEngine;

impl DiagnosticsEngine {
    /// Run the fastest available syntax/type checker for `rel_path` inside `workspace`.
    pub async fn check_file(workspace: &Path, rel_path: &str) -> DiagnosticReport {
        let started = Instant::now();
        let abs_path = workspace.join(rel_path);
        let ext = Path::new(rel_path)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);

        let (checker, ok, diagnostics) = match ext.as_deref() {
            Some("json") => check_json(&abs_path, rel_path).await,
            Some("js" | "mjs" | "cjs") => check_node(workspace, &abs_path, rel_path).await,
            Some("py") => check_python(workspace, &abs_path, rel_path).await,
            Some("ts" | "tsx") => check_typescript(workspace, rel_path).await,
            _ => ("none", true, Vec::new()),
        };

        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

        DiagnosticReport {
            file: rel_path.to_string(),
            checker: checker.to_string(),
            duration_ms,
            ok,
            diagnostics,
        }
    }
}

async fn check_json(abs_path: &Path, rel_path: &str) -> (&'static str, bool, Vec<DiagnosticItem>) {
    let content = match tokio::fs::read_to_string(abs_path).await {
        Ok(text) => text,
        Err(err) => {
            return (
                "json",
                false,
                vec![DiagnosticItem {
                    file: rel_path.to_string(),
                    line: 1,
                    column: 1,
                    severity: DiagnosticSeverity::Error,
                    code: Some("io_error".to_string()),
                    message: format!("failed to read file: {err}"),
                }],
            );
        }
    };

    match serde_json::from_str::<serde_json::Value>(&content) {
        Ok(_) => ("json", true, Vec::new()),
        Err(err) => (
            "json",
            false,
            vec![DiagnosticItem {
                file: rel_path.to_string(),
                line: err.line(),
                column: err.column(),
                severity: DiagnosticSeverity::Error,
                code: Some("json_syntax".to_string()),
                message: err.to_string(),
            }],
        ),
    }
}

async fn check_node(
    workspace: &Path,
    abs_path: &Path,
    rel_path: &str,
) -> (&'static str, bool, Vec<DiagnosticItem>) {
    let Ok(node_bin) = which::which("node") else {
        return ("none", true, Vec::new());
    };

    let mut cmd = tokio::process::Command::new(node_bin);
    cmd.arg("--check").arg(abs_path);
    configure_hidden_tokio_command(&mut cmd);
    set_clean_current_dir_tokio(&mut cmd, workspace);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    match run_bounded_output(cmd).await {
        CommandOutcome::Finished(output) => {
            if output.status.success() {
                ("node", true, Vec::new())
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let diagnostics = parse_node_stderr(&stderr, rel_path);
                ("node", false, diagnostics)
            }
        }
        CommandOutcome::TimedOut => ("node", false, vec![timeout_diagnostic(rel_path, "node")]),
        CommandOutcome::SpawnFailed(err) => (
            "node",
            false,
            vec![spawn_error_diagnostic(rel_path, "node", &err)],
        ),
    }
}

async fn check_python(
    workspace: &Path,
    abs_path: &Path,
    rel_path: &str,
) -> (&'static str, bool, Vec<DiagnosticItem>) {
    let python_bin = which::which("python").or_else(|_| which::which("python3"));
    let Ok(py_bin) = python_bin else {
        return ("none", true, Vec::new());
    };

    let mut cmd = tokio::process::Command::new(py_bin);
    cmd.args(["-m", "py_compile"]).arg(abs_path);
    configure_hidden_tokio_command(&mut cmd);
    set_clean_current_dir_tokio(&mut cmd, workspace);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    match run_bounded_output(cmd).await {
        CommandOutcome::Finished(output) => {
            if output.status.success() {
                ("py_compile", true, Vec::new())
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let combined = if stderr.trim().is_empty() {
                    stdout.as_ref()
                } else {
                    stderr.as_ref()
                };
                let diagnostics = parse_python_stderr(combined, rel_path);
                ("py_compile", false, diagnostics)
            }
        }
        CommandOutcome::TimedOut => (
            "py_compile",
            false,
            vec![timeout_diagnostic(rel_path, "py_compile")],
        ),
        CommandOutcome::SpawnFailed(err) => (
            "py_compile",
            false,
            vec![spawn_error_diagnostic(rel_path, "py_compile", &err)],
        ),
    }
}

async fn check_typescript(
    workspace: &Path,
    rel_path: &str,
) -> (&'static str, bool, Vec<DiagnosticItem>) {
    if !workspace.join("tsconfig.json").exists() {
        return ("none", true, Vec::new());
    }
    let Ok(tsc_bin) = which::which("tsc") else {
        return ("none", true, Vec::new());
    };

    let mut cmd = tokio::process::Command::new(tsc_bin);
    cmd.args(["--noEmit", "--pretty", "false"]);
    configure_hidden_tokio_command(&mut cmd);
    set_clean_current_dir_tokio(&mut cmd, workspace);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    match run_bounded_output(cmd).await {
        CommandOutcome::Finished(output) => {
            if output.status.success() {
                return ("tsc", true, Vec::new());
            }
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let mut diagnostics = parse_tsc_output(&stdout, rel_path);
            if diagnostics.is_empty() && !stderr.trim().is_empty() {
                diagnostics = parse_tsc_output(&stderr, rel_path);
            }
            let ok = diagnostics.is_empty();
            ("tsc", ok, diagnostics)
        }
        CommandOutcome::TimedOut => ("tsc", false, vec![timeout_diagnostic(rel_path, "tsc")]),
        CommandOutcome::SpawnFailed(err) => (
            "tsc",
            false,
            vec![spawn_error_diagnostic(rel_path, "tsc", &err)],
        ),
    }
}

enum CommandOutcome {
    Finished(std::process::Output),
    TimedOut,
    SpawnFailed(std::io::Error),
}

async fn run_bounded_output(mut cmd: tokio::process::Command) -> CommandOutcome {
    let child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return CommandOutcome::SpawnFailed(err),
    };

    match tokio::time::timeout(CHECK_TIMEOUT, child.wait_with_output()).await {
        Ok(Ok(output)) => CommandOutcome::Finished(output),
        Ok(Err(err)) => CommandOutcome::SpawnFailed(err),
        Err(_) => CommandOutcome::TimedOut,
    }
}

fn timeout_diagnostic(rel_path: &str, checker: &str) -> DiagnosticItem {
    DiagnosticItem {
        file: rel_path.to_string(),
        line: 1,
        column: 1,
        severity: DiagnosticSeverity::Error,
        code: Some("checker_timeout".to_string()),
        message: format!("{checker} timed out after {}s", CHECK_TIMEOUT.as_secs()),
    }
}

fn spawn_error_diagnostic(rel_path: &str, checker: &str, err: &std::io::Error) -> DiagnosticItem {
    DiagnosticItem {
        file: rel_path.to_string(),
        line: 1,
        column: 1,
        severity: DiagnosticSeverity::Error,
        code: Some("checker_spawn_error".to_string()),
        message: format!("failed to run {checker}: {err}"),
    }
}

fn truncate_message(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= MAX_FALLBACK_MSG_LEN {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(MAX_FALLBACK_MSG_LEN).collect();
        out.push_str("...");
        out
    }
}

/// Parse `node --check` stderr output into diagnostics.
fn parse_node_stderr(stderr: &str, rel_path: &str) -> Vec<DiagnosticItem> {
    let mut line_num: Option<usize> = None;
    let mut column_num: usize = 1;
    let mut message: Option<String> = None;

    for raw_line in stderr.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if line_num.is_none() {
            if let Some((_prefix, line_str)) = trimmed.rsplit_once(':') {
                if let Ok(parsed_line) = line_str.trim().parse::<usize>() {
                    if parsed_line > 0 {
                        line_num = Some(parsed_line);
                        continue;
                    }
                }
            }
        }

        if trimmed.starts_with('^') && trimmed.chars().all(|c| c == '^') {
            if let Some(pos) = raw_line.find('^') {
                column_num = pos.saturating_add(1);
            }
            continue;
        }

        if message.is_none()
            && (trimmed.starts_with("SyntaxError:")
                || trimmed.starts_with("ReferenceError:")
                || trimmed.starts_with("TypeError:")
                || trimmed.starts_with("Error:"))
        {
            message = Some(trimmed.to_string());
            break;
        }
    }

    let final_msg = message.unwrap_or_else(|| {
        let fallback = truncate_message(stderr);
        if fallback.is_empty() {
            "node syntax check failed".to_string()
        } else {
            fallback
        }
    });

    vec![DiagnosticItem {
        file: rel_path.to_string(),
        line: line_num.unwrap_or(1),
        column: column_num,
        severity: DiagnosticSeverity::Error,
        code: Some("js_syntax".to_string()),
        message: final_msg,
    }]
}

/// Parse `python -m py_compile` stderr output into diagnostics.
fn parse_python_stderr(stderr: &str, rel_path: &str) -> Vec<DiagnosticItem> {
    let mut line_num: Option<usize> = None;
    let mut column_num: usize = 1;
    let mut message: Option<String> = None;

    for raw_line in stderr.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Format 1: `Sorry: IndentationError: unexpected indent (bad.py, line 4)`
        if let Some(rest) = trimmed.strip_prefix("Sorry:") {
            let rest = rest.trim();
            if let Some(parsed) = extract_paren_line_number(rest) {
                line_num = Some(parsed);
            }
            message = Some(rest.to_string());
            break;
        }

        // Format 2: `File "path/to/file.py", line 12`
        if trimmed.starts_with("File ") {
            if let Some(idx) = trimmed.rfind("line ") {
                let after = &trimmed[idx + 5..];
                let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let Ok(parsed) = digits.parse::<usize>() {
                    if parsed > 0 {
                        line_num = Some(parsed);
                    }
                }
            }
            continue;
        }

        // Caret line under the offending source line
        if trimmed.starts_with('^') && trimmed.chars().all(|c| c == '^' || c == '~') {
            if let Some(pos) = raw_line.find('^') {
                // Python prints 4 leading spaces before the source snippet line.
                column_num = pos.saturating_sub(4).saturating_add(1);
            }
            continue;
        }

        if trimmed.contains("Error:") {
            message = Some(trimmed.to_string());
        }
    }

    let final_msg = message.unwrap_or_else(|| {
        let fallback = truncate_message(stderr);
        if fallback.is_empty() {
            "python syntax check failed".to_string()
        } else {
            fallback
        }
    });

    vec![DiagnosticItem {
        file: rel_path.to_string(),
        line: line_num.unwrap_or(1),
        column: column_num,
        severity: DiagnosticSeverity::Error,
        code: Some("py_syntax".to_string()),
        message: final_msg,
    }]
}

fn extract_paren_line_number(text: &str) -> Option<usize> {
    let idx = text.rfind("line ")?;
    let after = &text[idx + 5..];
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<usize>().ok().filter(|&n| n > 0)
}

/// Normalize a path string to forward slashes without leading `./`.
fn normalize_rel_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    normalized
        .strip_prefix("./")
        .unwrap_or(&normalized)
        .to_string()
}

fn paths_match(reported: &str, target_rel: &str) -> bool {
    let norm_reported = normalize_rel_path(reported);
    let norm_target = normalize_rel_path(target_rel);
    if norm_reported.eq_ignore_ascii_case(&norm_target) {
        return true;
    }
    let suffix = format!("/{norm_target}");
    norm_reported
        .to_ascii_lowercase()
        .ends_with(&suffix.to_ascii_lowercase())
}

/// Parse `tsc --noEmit --pretty false` output lines matching `rel_path`.
///
/// Expected format: `file(line,col): error TSxxxx: message`
fn parse_tsc_output(output: &str, rel_path: &str) -> Vec<DiagnosticItem> {
    let mut items = Vec::new();

    for raw_line in output.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Split at `): ` separating `file(line,col` from `error TSxxxx: message`
        let Some((lhs, rhs)) = trimmed.split_once("): ") else {
            continue;
        };
        let Some((file_part, coords_part)) = lhs.rsplit_once('(') else {
            continue;
        };
        let Some((line_str, col_str)) = coords_part.split_once(',') else {
            continue;
        };
        let Ok(line) = line_str.trim().parse::<usize>() else {
            continue;
        };
        let Ok(column) = col_str.trim().parse::<usize>() else {
            continue;
        };

        if !paths_match(file_part.trim(), rel_path) {
            continue;
        }

        let (severity, rest) = if let Some(after) = rhs.strip_prefix("error ") {
            (DiagnosticSeverity::Error, after)
        } else if let Some(after) = rhs.strip_prefix("warning ") {
            (DiagnosticSeverity::Warning, after)
        } else if let Some(after) = rhs.strip_prefix("message ") {
            (DiagnosticSeverity::Info, after)
        } else {
            (DiagnosticSeverity::Error, rhs)
        };

        let (code, message) = match rest.split_once(": ") {
            Some((code_part, msg_part)) => {
                let code_trimmed = code_part.trim();
                let code = if code_trimmed.is_empty() {
                    None
                } else {
                    Some(code_trimmed.to_string())
                };
                (code, msg_part.trim().to_string())
            }
            None => (None, rest.trim().to_string()),
        };

        items.push(DiagnosticItem {
            file: rel_path.to_string(),
            line,
            column,
            severity,
            code,
            message,
        });
    }

    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn invalid_json_returns_exact_line_and_column() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("broken.json");
        std::fs::write(&path, "{\n  \"a\": 1,\n  \"b\": \n}\n").expect("write json");

        let report = DiagnosticsEngine::check_file(dir.path(), "broken.json").await;
        assert!(!report.ok);
        assert_eq!(report.checker, "json");
        assert_eq!(report.file, "broken.json");
        assert_eq!(report.diagnostics.len(), 1);
        let diag = &report.diagnostics[0];
        assert_eq!(diag.line, 4);
        assert_eq!(diag.column, 1);
        assert_eq!(diag.severity, DiagnosticSeverity::Error);
    }

    #[tokio::test]
    async fn valid_json_returns_ok_with_empty_diagnostics() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("valid.json");
        std::fs::write(&path, "{\"name\": \"fero\", \"ok\": true}\n").expect("write json");

        let report = DiagnosticsEngine::check_file(dir.path(), "valid.json").await;
        assert!(report.ok);
        assert_eq!(report.checker, "json");
        assert!(report.diagnostics.is_empty());
    }

    #[tokio::test]
    async fn invalid_js_returns_error_when_node_installed() {
        if which::which("node").is_err() {
            return;
        }
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("bad.js");
        std::fs::write(&path, "const a = 1;\nconst x = {;\n").expect("write js");

        let report = DiagnosticsEngine::check_file(dir.path(), "bad.js").await;
        assert!(!report.ok);
        assert_eq!(report.checker, "node");
        assert!(!report.diagnostics.is_empty());
        assert_eq!(report.diagnostics[0].severity, DiagnosticSeverity::Error);
        assert_eq!(report.diagnostics[0].line, 2);
    }

    #[tokio::test]
    async fn unknown_extension_returns_fast_ok() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("notes.unknownext");
        std::fs::write(&path, "hello world").expect("write file");

        let report = DiagnosticsEngine::check_file(dir.path(), "notes.unknownext").await;
        assert!(report.ok);
        assert_eq!(report.checker, "none");
        assert!(report.diagnostics.is_empty());
    }

    #[test]
    fn parse_tsc_output_filters_to_target_file() {
        let sample = "\
src/app.ts(12,5): error TS2322: Type 'string' is not assignable to type 'number'.\n\
src/other.ts(3,1): error TS2304: Cannot find name 'foo'.\n\
src\\app.ts(20,9): warning TS6133: 'unused' is declared but its value is never read.\n";

        let diags = parse_tsc_output(sample, "src/app.ts");
        assert_eq!(diags.len(), 2);
        assert_eq!(diags[0].line, 12);
        assert_eq!(diags[0].column, 5);
        assert_eq!(diags[0].severity, DiagnosticSeverity::Error);
        assert_eq!(diags[0].code.as_deref(), Some("TS2322"));
        assert!(diags[0].message.contains("not assignable"));

        assert_eq!(diags[1].line, 20);
        assert_eq!(diags[1].column, 9);
        assert_eq!(diags[1].severity, DiagnosticSeverity::Warning);
        assert_eq!(diags[1].code.as_deref(), Some("TS6133"));
    }

    #[test]
    fn parse_python_stderr_handles_both_formats() {
        let sorry = "Sorry: IndentationError: unexpected indent (bad.py, line 4)\n";
        let d1 = parse_python_stderr(sorry, "bad.py");
        assert_eq!(d1.len(), 1);
        assert_eq!(d1[0].line, 4);
        assert!(d1[0].message.contains("IndentationError"));

        let tb = "  File \"bad.py\", line 2\n    def foo(:\n            ^\nSyntaxError: invalid syntax\n";
        let d2 = parse_python_stderr(tb, "bad.py");
        assert_eq!(d2.len(), 1);
        assert_eq!(d2[0].line, 2);
        assert_eq!(d2[0].column, 9);
        assert_eq!(d2[0].message, "SyntaxError: invalid syntax");
    }
}
