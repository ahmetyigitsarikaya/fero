//! Self-contained loop, stall, and edit-failure recovery tracker for the agent runtime.

use std::collections::{HashMap, HashSet};

/// Action to take after an edit/replace failure on a specific file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditLoopAction {
    /// Allow the agent to retry normally.
    Continue,
    /// Inject a one-time strategy hint instructing the agent to rewrite the file cleanly with `write_file`.
    InjectWriteFileRecovery,
    /// Repeated edit failures persisted even after recovery injection; abort the tool loop.
    AbortToolLoop,
}

/// Action to take after a soft-cut streaming loop break.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoftCutAction {
    /// Retry the turn with action-forcing (`tool_choice: "required"`).
    RetryWithActionForce,
    /// Consecutive recovery failures reached threshold; switch to fallback model or abort.
    FallbackOrAbort,
}

/// Action to take after a streaming stall timeout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StallAction {
    /// Retry the turn with a compact-output/continuation hint.
    RetryWithHint,
    /// Consecutive stalls exceeded retry budget; switch to fallback model or abort.
    FallbackOrAbort,
}

/// Tracks consecutive recovery, stall, soft-cut, and per-file edit/read loop counters.
#[derive(Debug, Default, Clone)]
pub struct RecoveryTracker {
    pub consecutive_nudges: u32,
    pub consecutive_empty_or_eof: u32,
    pub consecutive_recovery_failures: u32,
    pub consecutive_stall_retries: u32,
    pub consecutive_loop_breaks: u32,
    pub per_file_edit_failures: HashMap<String, u32>,
    pub per_file_read_repeats: HashMap<String, u32>,
    pub strategy_recovery_injected: HashSet<String>,
}

impl RecoveryTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a successful tool call, resetting consecutive failure/stall/nudge counters
    /// and clearing per-file loop tracking when a file mutation succeeds.
    pub fn record_tool_success(&mut self, tool_name: &str, path: Option<&str>) {
        self.consecutive_nudges = 0;
        self.consecutive_empty_or_eof = 0;
        self.consecutive_recovery_failures = 0;
        self.consecutive_stall_retries = 0;
        self.consecutive_loop_breaks = 0;

        if matches!(
            tool_name,
            "write_file" | "append_file" | "edit_file" | "replace_lines" | "delete_file"
        ) {
            if let Some(p) = path.map(str::trim).filter(|s| !s.is_empty()) {
                self.per_file_edit_failures.remove(p);
                self.per_file_read_repeats.remove(p);
                self.strategy_recovery_injected.remove(p);
            }
        }
    }

    /// Record an edit failure for `path`.
    ///
    /// On the 3rd failure for a file, marks recovery as injected and returns
    /// `EditLoopAction::InjectWriteFileRecovery`. Any subsequent failure on the same file
    /// before a successful mutation returns `EditLoopAction::AbortToolLoop`.
    pub fn record_edit_failure(&mut self, path: &str) -> EditLoopAction {
        let key = path.trim().to_string();
        if key.is_empty() {
            return EditLoopAction::Continue;
        }
        let count = self.per_file_edit_failures.entry(key.clone()).or_insert(0);
        *count = count.saturating_add(1);

        if self.strategy_recovery_injected.contains(&key) {
            return EditLoopAction::AbortToolLoop;
        }
        if *count >= 3 {
            self.strategy_recovery_injected.insert(key);
            *count = 0;
            return EditLoopAction::InjectWriteFileRecovery;
        }
        EditLoopAction::Continue
    }

    /// Record a repeated `read_file` call on `path`.
    ///
    /// Returns `true` once when the read repeat count reaches 3 and recovery has not yet been
    /// injected for `path`, signalling that a strategy recovery hint should be injected.
    pub fn record_read_repeat(&mut self, path: &str) -> bool {
        let key = path.trim().to_string();
        if key.is_empty() {
            return false;
        }
        let count = self.per_file_read_repeats.entry(key.clone()).or_insert(0);
        *count = count.saturating_add(1);
        if *count >= 3 && !self.strategy_recovery_injected.contains(&key) {
            self.strategy_recovery_injected.insert(key);
            return true;
        }
        false
    }

    /// Record a soft-cut streaming loop break, incrementing loop-break and recovery-failure
    /// counters independently of stall retries.
    pub fn record_soft_cut(&mut self) -> SoftCutAction {
        self.consecutive_loop_breaks = self.consecutive_loop_breaks.saturating_add(1);
        self.consecutive_recovery_failures = self.consecutive_recovery_failures.saturating_add(1);
        if self.consecutive_recovery_failures >= 3 {
            SoftCutAction::FallbackOrAbort
        } else {
            SoftCutAction::RetryWithActionForce
        }
    }

    /// Record a stream stall timeout independently of soft-cut loop breaks.
    pub fn record_stall(&mut self) -> StallAction {
        self.consecutive_stall_retries = self.consecutive_stall_retries.saturating_add(1);
        if self.consecutive_stall_retries <= 2 {
            StallAction::RetryWithHint
        } else {
            StallAction::FallbackOrAbort
        }
    }

    /// Reset `consecutive_recovery_failures` (e.g. after switching to a fallback model).
    pub fn reset_recovery_failures(&mut self) {
        self.consecutive_recovery_failures = 0;
    }

    /// Reset `consecutive_stall_retries` (e.g. after switching to a fallback model).
    pub fn reset_stall_retries(&mut self) {
        self.consecutive_stall_retries = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_success_resets_counters_and_mutated_file_tracking() {
        let mut tracker = RecoveryTracker::new();
        tracker.consecutive_nudges = 2;
        tracker.consecutive_empty_or_eof = 1;
        tracker.record_soft_cut();
        tracker.record_stall();
        assert_eq!(
            tracker.record_edit_failure("src/main.rs"),
            EditLoopAction::Continue
        );
        assert_eq!(
            tracker.record_edit_failure("src/main.rs"),
            EditLoopAction::Continue
        );
        assert!(!tracker.record_read_repeat("src/main.rs"));

        tracker.record_tool_success("write_file", Some("src/main.rs"));

        assert_eq!(tracker.consecutive_nudges, 0);
        assert_eq!(tracker.consecutive_empty_or_eof, 0);
        assert_eq!(tracker.consecutive_recovery_failures, 0);
        assert_eq!(tracker.consecutive_stall_retries, 0);
        assert_eq!(tracker.consecutive_loop_breaks, 0);
        assert!(!tracker.per_file_edit_failures.contains_key("src/main.rs"));
        assert!(!tracker.per_file_read_repeats.contains_key("src/main.rs"));
        assert!(!tracker.strategy_recovery_injected.contains("src/main.rs"));
    }

    #[test]
    fn edit_failure_escalation_injects_recovery_then_aborts() {
        let mut tracker = RecoveryTracker::new();

        assert_eq!(
            tracker.record_edit_failure("src/app.rs"),
            EditLoopAction::Continue
        );
        assert_eq!(
            tracker.record_edit_failure("src/app.rs"),
            EditLoopAction::Continue
        );
        assert_eq!(
            tracker.record_edit_failure("src/app.rs"),
            EditLoopAction::InjectWriteFileRecovery
        );
        assert!(tracker.strategy_recovery_injected.contains("src/app.rs"));

        // Next failure on the same file escalates directly to AbortToolLoop
        assert_eq!(
            tracker.record_edit_failure("src/app.rs"),
            EditLoopAction::AbortToolLoop
        );

        // Other files are tracked independently
        assert_eq!(
            tracker.record_edit_failure("src/other.rs"),
            EditLoopAction::Continue
        );
    }

    #[test]
    fn read_repeat_triggers_recovery_hint_once_at_three() {
        let mut tracker = RecoveryTracker::new();
        assert!(!tracker.record_read_repeat("src/lib.rs"));
        assert!(!tracker.record_read_repeat("src/lib.rs"));
        assert!(tracker.record_read_repeat("src/lib.rs"));
        // Already injected, should not trigger again
        assert!(!tracker.record_read_repeat("src/lib.rs"));
    }

    #[test]
    fn soft_cut_and_stall_counters_are_independent() {
        let mut tracker = RecoveryTracker::new();

        assert_eq!(
            tracker.record_soft_cut(),
            SoftCutAction::RetryWithActionForce
        );
        assert_eq!(tracker.consecutive_loop_breaks, 1);
        assert_eq!(tracker.consecutive_recovery_failures, 1);
        assert_eq!(tracker.consecutive_stall_retries, 0);

        assert_eq!(tracker.record_stall(), StallAction::RetryWithHint);
        assert_eq!(tracker.consecutive_stall_retries, 1);
        assert_eq!(tracker.consecutive_loop_breaks, 1);
        assert_eq!(tracker.consecutive_recovery_failures, 1);

        assert_eq!(tracker.record_stall(), StallAction::RetryWithHint);
        assert_eq!(tracker.consecutive_stall_retries, 2);
        assert_eq!(tracker.record_stall(), StallAction::FallbackOrAbort);
        assert_eq!(tracker.consecutive_stall_retries, 3);

        // Soft-cut counter remained unaffected by stalls
        assert_eq!(
            tracker.record_soft_cut(),
            SoftCutAction::RetryWithActionForce
        );
        assert_eq!(tracker.record_soft_cut(), SoftCutAction::FallbackOrAbort);
        assert_eq!(tracker.consecutive_loop_breaks, 3);
        assert_eq!(tracker.consecutive_recovery_failures, 3);
    }
}
