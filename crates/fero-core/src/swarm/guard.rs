//! Swarm v2 safety guards:
//! - Shared atomic token budget (`SwarmTokenBudget`) across all parallel subagents
//! - `ToolLoopDetector` hashing `(tool_name, canonical_args, error_kind)` to catch thrashing
//! - Consecutive malformed/empty turn detector

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use sha2::{Digest, Sha256};

/// Shared atomic token budget across an entire swarm execution.
#[derive(Clone, Debug)]
pub struct SwarmTokenBudget {
    used: Arc<AtomicU64>,
    limit: u64,
}

impl SwarmTokenBudget {
    pub fn new(limit: u64) -> Self {
        Self {
            used: Arc::new(AtomicU64::new(0)),
            limit: limit.max(1),
        }
    }

    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Add tokens and return `true` if still within budget, `false` if exceeded.
    pub fn record(&self, tokens: u64) -> bool {
        let total = self.used.fetch_add(tokens, Ordering::Relaxed) + tokens;
        total <= self.limit
    }

    pub fn is_exceeded(&self) -> bool {
        self.used.load(Ordering::Relaxed) >= self.limit
    }
}

/// Detects identical repeating failing tool calls or consecutive empty/malformed responses.
#[derive(Debug, Default)]
pub struct ToolLoopDetector {
    max_repeats: u32,
    failure_counts: HashMap<String, u32>,
    consecutive_empty: u32,
}

impl ToolLoopDetector {
    pub fn new(max_repeats: u32) -> Self {
        Self {
            max_repeats: max_repeats.max(2),
            failure_counts: HashMap::new(),
            consecutive_empty: 0,
        }
    }

    /// Record a failed tool call; returns `Some(reason)` if thrashing threshold is reached.
    pub fn record_tool_failure(
        &mut self,
        tool_name: &str,
        canonical_args: &str,
        error_kind: &str,
    ) -> Option<String> {
        let mut hasher = Sha256::new();
        hasher.update(tool_name.as_bytes());
        hasher.update(b"|");
        hasher.update(canonical_args.as_bytes());
        hasher.update(b"|");
        hasher.update(error_kind.as_bytes());
        let fp = format!("{:x}", hasher.finalize());

        let count = self.failure_counts.entry(fp).or_insert(0);
        *count += 1;
        if *count >= self.max_repeats {
            return Some(format!(
                "ToolLoop detected: '{tool_name}' failed identically {} times ({error_kind})",
                *count
            ));
        }
        None
    }

    /// Record an empty or malformed turn response; returns `Some(reason)` on 3 consecutive hits.
    pub fn record_empty_or_malformed(&mut self) -> Option<String> {
        self.consecutive_empty += 1;
        if self.consecutive_empty >= self.max_repeats {
            return Some(format!(
                "ToolLoop detected: {} consecutive empty/malformed LLM responses",
                self.consecutive_empty
            ));
        }
        None
    }

    pub fn reset_empty_streak(&mut self) {
        self.consecutive_empty = 0;
    }
}
