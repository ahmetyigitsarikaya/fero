//! Worker time-budget tracker for Swarm sub-agents.
//!
//! Tracks wall-clock elapsed time, LLM wait time, tool execution time,
//! a one-shot 75% soft warning, and hard budget expiration.

use std::time::Instant;

/// Returns the current UTC timestamp in Unix epoch milliseconds.
pub fn now_epoch_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Tracks wall-clock budget and time breakdown for a single Swarm worker execution.
#[derive(Debug, Clone)]
pub struct WorkerTimer {
    started_at_ms: i64,
    started_instant: Instant,
    budget_secs: u64,
    llm_wait_ms: u64,
    tool_exec_ms: u64,
    soft_warning_sent: bool,
}

impl WorkerTimer {
    /// Starts a new worker timer with the given time budget in seconds (`0` disables expiry).
    pub fn new(budget_secs: u64) -> Self {
        Self {
            started_at_ms: now_epoch_ms(),
            started_instant: Instant::now(),
            budget_secs,
            llm_wait_ms: 0,
            tool_exec_ms: 0,
            soft_warning_sent: false,
        }
    }

    /// Returns the UTC epoch millisecond timestamp when the worker started.
    pub fn started_at_ms(&self) -> i64 {
        self.started_at_ms
    }

    /// Returns total monotonic elapsed time in milliseconds since timer creation.
    pub fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started_instant.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Returns remaining whole seconds in the budget (rounded up while time remains, `0` if expired or unbounded).
    pub fn remaining_secs(&self) -> u64 {
        if self.budget_secs == 0 {
            return 0;
        }
        let budget_ms = self.budget_secs.saturating_mul(1000);
        let remaining_ms = budget_ms.saturating_sub(self.elapsed_ms());
        if remaining_ms == 0 {
            0
        } else {
            remaining_ms.saturating_add(999) / 1000
        }
    }

    /// Accumulates time spent waiting on LLM responses in milliseconds.
    pub fn add_llm_wait_ms(&mut self, ms: u64) {
        self.llm_wait_ms = self.llm_wait_ms.saturating_add(ms);
    }

    /// Accumulates time spent executing tools in milliseconds.
    pub fn add_tool_exec_ms(&mut self, ms: u64) {
        self.tool_exec_ms = self.tool_exec_ms.saturating_add(ms);
    }

    /// Returns accumulated LLM wait time in milliseconds.
    pub fn llm_wait_ms(&self) -> u64 {
        self.llm_wait_ms
    }

    /// Returns accumulated tool execution time in milliseconds.
    pub fn tool_exec_ms(&self) -> u64 {
        self.tool_exec_ms
    }

    /// Emits a one-shot wrap-up warning once 75% of `budget_secs` has elapsed.
    pub fn check_soft_warning(&mut self) -> Option<String> {
        let threshold_ms = self.budget_secs.saturating_mul(750);
        if self.budget_secs > 0 && !self.soft_warning_sent && self.elapsed_ms() >= threshold_ms {
            self.soft_warning_sent = true;
            Some(format!(
                "Zaman bütçenin %75'ini kullandın (kalan: {}s). Yeni keşif yapma, mevcut değişikliklerini doğrulayıp `finish_subtask` ile teslim et.",
                self.remaining_secs()
            ))
        } else {
            None
        }
    }

    /// Returns `true` when `budget_secs > 0` and elapsed time has reached or exceeded 100% of the budget.
    pub fn is_expired(&self) -> bool {
        self.budget_secs > 0 && self.elapsed_ms() >= self.budget_secs.saturating_mul(1000)
    }

    #[cfg(test)]
    fn with_elapsed_for_test(budget_secs: u64, elapsed: std::time::Duration) -> Self {
        let started_instant = Instant::now()
            .checked_sub(elapsed)
            .unwrap_or_else(Instant::now);
        Self {
            started_at_ms: now_epoch_ms()
                .saturating_sub(i64::try_from(elapsed.as_millis()).unwrap_or(0)),
            started_instant,
            budget_secs,
            llm_wait_ms: 0,
            tool_exec_ms: 0,
            soft_warning_sent: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn tracks_elapsed_remaining_and_wait_buckets() {
        let mut timer = WorkerTimer::with_elapsed_for_test(100, Duration::from_secs(20));
        assert!(timer.started_at_ms() > 0);
        assert!(timer.elapsed_ms() >= 20_000);
        assert!(timer.remaining_secs() <= 80 && timer.remaining_secs() >= 79);

        timer.add_llm_wait_ms(1_250);
        timer.add_llm_wait_ms(750);
        timer.add_tool_exec_ms(400);
        assert_eq!(timer.llm_wait_ms(), 2_000);
        assert_eq!(timer.tool_exec_ms(), 400);
        assert!(!timer.is_expired());
        assert!(timer.check_soft_warning().is_none());
    }

    #[test]
    fn soft_warning_triggers_once_at_75_percent() {
        let mut timer = WorkerTimer::with_elapsed_for_test(100, Duration::from_secs(75));
        let warning = timer
            .check_soft_warning()
            .expect("should emit soft warning at 75% budget");
        assert!(warning.contains("%75"));
        assert!(warning.contains("finish_subtask"));
        assert!(!timer.is_expired());

        // Must not fire a second time.
        assert!(timer.check_soft_warning().is_none());
    }

    #[test]
    fn expires_cleanly_at_100_percent() {
        let timer = WorkerTimer::with_elapsed_for_test(60, Duration::from_secs(60));
        assert!(timer.is_expired());
        assert_eq!(timer.remaining_secs(), 0);
    }

    #[test]
    fn zero_budget_never_warns_or_expires() {
        let mut timer = WorkerTimer::with_elapsed_for_test(0, Duration::from_secs(120));
        assert!(!timer.is_expired());
        assert!(timer.check_soft_warning().is_none());
        assert_eq!(timer.remaining_secs(), 0);
    }
}
