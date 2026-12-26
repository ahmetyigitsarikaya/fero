//! Shell resilience engine: actionable recovery hints for PowerShell/bashisms and
//! common language runtime errors, plus consecutive-failure loop detection.

use fero_protocol::ShellRetryTelemetry;

/// Default maximum consecutive shell failures allowed without an intervening file edit.
pub const DEFAULT_MAX_CONSECUTIVE_FAILURES: u32 = 5;

/// Warning returned when the exact same normalized command fails repeatedly without changes.
pub const IDENTICAL_REPEAT_WARNING: &str =
    "Aynı komutu değiştirmeden tekrarlama; stderr'deki kök nedeni oku, kodu düzelt veya farklı araç kullan.";

/// Inspects a failed shell invocation and returns a targeted recovery hint when a known
/// PowerShell/bashism or language/runtime failure pattern is detected.
pub fn generate_recovery_hint(
    command: &str,
    stdout: &str,
    stderr: &str,
    exit_code: i32,
) -> Option<String> {
    if exit_code == 0 {
        return None;
    }

    let mut hints: Vec<&'static str> = Vec::new();
    let combined_output = if stdout.is_empty() {
        stderr.to_string()
    } else if stderr.is_empty() {
        stdout.to_string()
    } else {
        format!("{stderr}\n{stdout}")
    };

    // 1. Windows PowerShell / bashism detection
    if combined_output.contains("node-gyp")
        || combined_output.contains("gyp ERR!")
        || combined_output.contains("prebuild-install")
        || combined_output.contains("MSB8036")
        || ((command.contains("better-sqlite3") || command.contains("sqlite3"))
            && (combined_output.contains("Visual Studio")
                || combined_output.contains("build failed")
                || combined_output.contains("ERR!")))
    {
        hints.push(
            "Native C++ addon compilation (`sqlite3`/`better-sqlite3`/`node-gyp`) failed on Windows. Do NOT retry `npm install` repeatedly — switch immediately to zero-compile built-in `node:sqlite` (`DatabaseSync` in Node 22+) or an atomic pure-JS JSON store.",
        );
    }

    if command.contains("&&")
        || combined_output.contains("The token '&&' is not a valid statement separator")
        || combined_output.contains("ParserError")
    {
        hints.push(
            "PowerShell 5.1 does not support `&&` chaining or bash parser syntax; separate commands with `;` (e.g. `cmd1; if ($?) { cmd2 }`) or run them individually.",
        );
    }

    if has_command_with_flag(command, "rm", "-f")
        || has_command_with_flag(command, "rm", "-rf")
        || has_command_with_flag(command, "rm", "-fr")
    {
        hints.push(
            "Avoid bash `rm -f`/`rm -rf` in PowerShell; use `Remove-Item -Force -Recurse <path>` or the native `delete_file` tool.",
        );
    }

    if has_command_token(command, "grep") {
        hints.push(
            "Avoid Unix `grep` in PowerShell; use `Select-String -Pattern <pattern> -Path <path>` or the native `grep_search` tool.",
        );
    }

    if has_command_token(command, "head") {
        hints.push(
            "Avoid Unix `head` in PowerShell; use `Get-Content <path> -TotalCount <n>` or `Select-Object -First <n>` (or the native `read_file` tool).",
        );
    }

    if has_command_with_flag(command, "curl", "-s") || has_command_with_flag(command, "curl", "-sS")
    {
        hints.push(
            "Avoid Unix `curl -s` flags in PowerShell (where `curl` aliases `Invoke-WebRequest`); use the native `http_probe` tool or `Invoke-RestMethod`.",
        );
    }

    if has_command_with_flag(command, "mkdir", "-p") {
        hints.push(
            "Avoid Unix `mkdir -p` in PowerShell; use `New-Item -ItemType Directory -Force -Path <dir>`.",
        );
    }

    // 2. JS / Node / Rust / Python runtime & compiler errors
    if combined_output.contains("EADDRINUSE") {
        hints.push(
            "Port is already in use (`EADDRINUSE`); bind to ephemeral port `0` for tests or stop the conflicting background process with `terminal_stop(task_id)`.",
        );
    }

    if combined_output.contains("SyntaxError") || combined_output.contains("ReferenceError") {
        hints.push(
            "Fix the reported `SyntaxError`/`ReferenceError` in the cited source file and line, then re-run the command.",
        );
    }

    if combined_output.contains("ERR_MODULE_NOT_FOUND")
        || combined_output.contains("Cannot find module")
    {
        hints.push(
            "Resolve the missing Node/JS module (`ERR_MODULE_NOT_FOUND` / `Cannot find module`): verify the relative import path/extension or install the missing dependency, then re-run.",
        );
    }

    if combined_output.contains("error[E") {
        hints.push(
            "Fix the Rust compiler diagnostic (`error[E...]`) in the cited file and line, then re-run `cargo check` or `cargo test`.",
        );
    }

    if combined_output.contains("ModuleNotFoundError") {
        hints.push(
            "Resolve Python `ModuleNotFoundError`: verify the import path/working directory or install the missing package in the active Python environment, then re-run.",
        );
    }

    if hints.is_empty() {
        None
    } else {
        Some(hints.join(" "))
    }
}

/// Outcome of recording a shell command result against `ShellRecoveryState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellRecoveryOutcome {
    pub telemetry: ShellRetryTelemetry,
    pub warning_message: Option<String>,
    pub exhausted: bool,
}

/// Per-worker shell failure tracker that detects identical command loops and aborts
/// runaway shell retries when no file edits occur between failures.
#[derive(Debug, Clone)]
pub struct ShellRecoveryState {
    last_command: Option<String>,
    last_error_sig: Option<String>,
    identical_repeat_count: u32,
    consecutive_failures_without_edit: u32,
    max_consecutive_failures: u32,
}

impl Default for ShellRecoveryState {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellRecoveryState {
    /// Creates a new tracker with the default retry cap (`5`).
    pub fn new() -> Self {
        Self {
            last_command: None,
            last_error_sig: None,
            identical_repeat_count: 0,
            consecutive_failures_without_edit: 0,
            max_consecutive_failures: DEFAULT_MAX_CONSECUTIVE_FAILURES,
        }
    }

    /// Creates a new tracker with a custom consecutive-failure cap.
    pub fn with_max_consecutive_failures(max_consecutive_failures: u32) -> Self {
        Self {
            max_consecutive_failures,
            ..Self::new()
        }
    }

    /// Resets failure and repeat counters after the worker modifies a file.
    pub fn record_file_edit(&mut self) {
        self.consecutive_failures_without_edit = 0;
        self.identical_repeat_count = 0;
        self.last_command = None;
        self.last_error_sig = None;
    }

    /// Returns the number of consecutive shell failures since the last success or file edit.
    pub fn consecutive_failures_without_edit(&self) -> u32 {
        self.consecutive_failures_without_edit
    }

    /// Returns how many times the last normalized command has failed consecutively.
    pub fn identical_repeat_count(&self) -> u32 {
        self.identical_repeat_count
    }

    /// Returns the last observed failure signature, if any.
    pub fn last_error_sig(&self) -> Option<&str> {
        self.last_error_sig.as_deref()
    }

    /// Records the outcome of a shell command and produces structured retry telemetry,
    /// an optional loop warning, and an exhaustion flag.
    pub fn record_shell_result(
        &mut self,
        command: &str,
        exit_code: i32,
        duration_ms: u64,
        stdout_tail: &str,
        stderr_tail: &str,
    ) -> ShellRecoveryOutcome {
        if exit_code == 0 {
            self.consecutive_failures_without_edit = 0;
            self.identical_repeat_count = 0;
            self.last_command = None;
            self.last_error_sig = None;

            return ShellRecoveryOutcome {
                telemetry: ShellRetryTelemetry {
                    command: command.to_string(),
                    exit_code,
                    duration_ms,
                    consecutive_failures: 0,
                    recovery_hint: None,
                    aborted: false,
                },
                warning_message: None,
                exhausted: false,
            };
        }

        self.consecutive_failures_without_edit =
            self.consecutive_failures_without_edit.saturating_add(1);

        let normalized = normalize_command(command);
        let error_sig = build_error_signature(exit_code, stdout_tail, stderr_tail);

        if self.last_command.as_deref() == Some(normalized.as_str()) {
            self.identical_repeat_count = self.identical_repeat_count.saturating_add(1);
        } else {
            self.identical_repeat_count = 1;
        }
        self.last_command = Some(normalized);
        self.last_error_sig = Some(error_sig);

        let warning_message = if self.identical_repeat_count >= 2 {
            Some(IDENTICAL_REPEAT_WARNING.to_string())
        } else {
            None
        };

        let exhausted = self.max_consecutive_failures > 0
            && self.consecutive_failures_without_edit >= self.max_consecutive_failures;

        let recovery_hint = generate_recovery_hint(command, stdout_tail, stderr_tail, exit_code);

        ShellRecoveryOutcome {
            telemetry: ShellRetryTelemetry {
                command: command.to_string(),
                exit_code,
                duration_ms,
                consecutive_failures: self.consecutive_failures_without_edit,
                recovery_hint,
                aborted: exhausted,
            },
            warning_message,
            exhausted,
        }
    }
}

fn normalize_command(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn build_error_signature(exit_code: i32, stdout_tail: &str, stderr_tail: &str) -> String {
    let first_line = stderr_tail
        .lines()
        .chain(stdout_tail.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let truncated: String = first_line.chars().take(160).collect();
    format!("{exit_code}:{truncated}")
}

fn command_segments(command: &str) -> impl Iterator<Item = &str> {
    command
        .split([';', '|', '\n'])
        .flat_map(|part| part.split("&&"))
        .map(str::trim)
        .filter(|seg| !seg.is_empty())
}

fn has_command_token(command: &str, token: &str) -> bool {
    command_segments(command).any(|seg| {
        let mut parts = seg.split_whitespace();
        parts
            .next()
            .is_some_and(|first| first.eq_ignore_ascii_case(token))
    })
}

fn has_command_with_flag(command: &str, token: &str, flag: &str) -> bool {
    command_segments(command).any(|seg| {
        let mut parts = seg.split_whitespace();
        let Some(first) = parts.next() else {
            return false;
        };
        if !first.eq_ignore_ascii_case(token) {
            return false;
        }
        parts.any(|arg| arg == flag)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_exit_returns_no_hint() {
        assert_eq!(generate_recovery_hint("ls && pwd", "", "", 0), None);
    }

    #[test]
    fn powershell_and_bashism_hints() {
        let and_hint = generate_recovery_hint(
            "cargo check && cargo test",
            "",
            "The token '&&' is not a valid statement separator in this version.",
            1,
        )
        .expect("should produce PowerShell chaining hint");
        assert!(and_hint.contains(';'));

        let curl_hint = generate_recovery_hint(
            "curl -s http://127.0.0.1:8080/health",
            "",
            "Invoke-WebRequest : Parameter cannot be processed",
            1,
        )
        .expect("should produce curl hint");
        assert!(curl_hint.contains("http_probe"));

        let rm_hint = generate_recovery_hint(
            "rm -f dist/app.js",
            "",
            "Remove-Item : A parameter cannot be found that matches parameter name 'f'.",
            1,
        )
        .expect("should produce rm -f hint");
        assert!(rm_hint.contains("Remove-Item"));
        assert!(rm_hint.contains("delete_file"));

        let grep_hint = generate_recovery_hint("grep -rn foo src/", "", "grep not found", 1)
            .expect("should produce grep hint");
        assert!(grep_hint.contains("Select-String"));
        assert!(grep_hint.contains("grep_search"));

        let mkdir_hint = generate_recovery_hint("mkdir -p build/out", "", "mkdir failed", 1)
            .expect("should produce mkdir -p hint");
        assert!(mkdir_hint.contains("New-Item -ItemType Directory -Force"));
    }

    #[test]
    fn runtime_and_compiler_error_hints() {
        let syntax_hint = generate_recovery_hint(
            "node server.js",
            "",
            "SyntaxError: Unexpected token '}' at server.js:42",
            1,
        )
        .expect("should produce SyntaxError hint");
        assert!(syntax_hint.contains("SyntaxError"));

        let addr_hint = generate_recovery_hint(
            "node server.js",
            "",
            "Error: listen EADDRINUSE: address already in use :::3000",
            1,
        )
        .expect("should produce EADDRINUSE hint");
        assert!(addr_hint.contains("terminal_stop(task_id)"));
        assert!(addr_hint.contains('0'));

        let rust_hint = generate_recovery_hint(
            "cargo test",
            "",
            "error[E0425]: cannot find value `foo` in this scope",
            101,
        )
        .expect("should produce Rust error hint");
        assert!(rust_hint.contains("error[E"));

        let py_hint = generate_recovery_hint(
            "python app.py",
            "",
            "ModuleNotFoundError: No module named 'fastapi'",
            1,
        )
        .expect("should produce Python ModuleNotFoundError hint");
        assert!(py_hint.contains("ModuleNotFoundError"));
    }

    #[test]
    fn identical_command_twice_emits_warning() {
        let mut state = ShellRecoveryState::new();

        let first = state.record_shell_result("npm test", 1, 120, "", "SyntaxError: bad token");
        assert!(first.warning_message.is_none());
        assert!(!first.exhausted);
        assert_eq!(first.telemetry.consecutive_failures, 1);

        let second = state.record_shell_result("npm   test", 1, 110, "", "SyntaxError: bad token");
        assert_eq!(
            second.warning_message.as_deref(),
            Some(IDENTICAL_REPEAT_WARNING)
        );
        assert!(!second.exhausted);
        assert_eq!(second.telemetry.consecutive_failures, 2);
    }

    #[test]
    fn record_file_edit_resets_failure_and_repeat_counters() {
        let mut state = ShellRecoveryState::new();

        let _ = state.record_shell_result("cargo test", 101, 200, "", "error[E0308]");
        let second = state.record_shell_result("cargo test", 101, 200, "", "error[E0308]");
        assert!(second.warning_message.is_some());
        assert_eq!(state.consecutive_failures_without_edit(), 2);

        state.record_file_edit();
        assert_eq!(state.consecutive_failures_without_edit(), 0);
        assert_eq!(state.identical_repeat_count(), 0);

        let after_edit = state.record_shell_result("cargo test", 101, 180, "", "error[E0308]");
        assert!(after_edit.warning_message.is_none());
        assert_eq!(after_edit.telemetry.consecutive_failures, 1);
        assert!(!after_edit.exhausted);
    }

    #[test]
    fn exhausted_after_five_consecutive_failures_without_edit() {
        let mut state = ShellRecoveryState::new();

        for i in 1..=4 {
            let cmd = format!("cargo test --test t{i}");
            let out = state.record_shell_result(&cmd, 101, 50, "", "error[E0425]");
            assert!(!out.exhausted, "should not be exhausted on failure {i}");
            assert!(!out.telemetry.aborted);
            assert_eq!(out.telemetry.consecutive_failures, i);
        }

        let fifth = state.record_shell_result("cargo test --test t5", 101, 50, "", "error[E0425]");
        assert!(fifth.exhausted);
        assert!(fifth.telemetry.aborted);
        assert_eq!(fifth.telemetry.consecutive_failures, 5);
    }

    #[test]
    fn success_resets_counters() {
        let mut state = ShellRecoveryState::new();
        let _ = state.record_shell_result("npm test", 1, 50, "", "fail");
        let _ = state.record_shell_result("npm test", 1, 50, "", "fail");

        let ok = state.record_shell_result("npm test", 0, 40, "ok", "");
        assert!(!ok.exhausted);
        assert!(!ok.telemetry.aborted);
        assert!(ok.warning_message.is_none());
        assert!(ok.telemetry.recovery_hint.is_none());
        assert_eq!(ok.telemetry.consecutive_failures, 0);
        assert_eq!(state.consecutive_failures_without_edit(), 0);
    }
}
