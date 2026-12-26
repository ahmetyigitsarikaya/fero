//! Automation rule TOML schema parser (Phase 3 ready).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{CoreError, Result};

/// Top-level automation rule (matches ARCHITECTURE.md example).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomationRule {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_profile")]
    pub profile: String, // "safe" | "dev" | "turbo"
    pub trigger: Trigger,
    #[serde(default)]
    pub condition: Option<Condition>,
    pub action: Action,
    #[serde(default)]
    pub limits: Limits,
}

fn default_true() -> bool {
    true
}
fn default_profile() -> String {
    "dev".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Trigger {
    FileChange {
        paths: Vec<String>,
        debounce_ms: u64,
    },
    Schedule {
        cron: String,
        timezone: Option<String>,
    },
    LogPattern {
        pattern: String,
        source: String,
    },
    ProcessExit {
        name: String,
    },
    Webhook {
        path: String,
        secret_env: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub command: String,
    #[serde(default = "default_true")]
    pub run_on_nonzero_exit: bool,
    #[serde(default)]
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Action {
    pub skill: String,
    pub prompt: String,
    #[serde(default)]
    pub args: HashMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Limits {
    #[serde(default = "default_cooldown")]
    pub cooldown_sec: u64,
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    #[serde(default = "default_token_budget")]
    pub daily_token_budget: u64,
}

fn default_cooldown() -> u64 {
    300
}
fn default_max_retries() -> u32 {
    3
}
fn default_token_budget() -> u64 {
    150_000
}

/// Parse automation TOML from a file or string.
pub fn parse_automation(toml_str: &str) -> Result<AutomationRule> {
    toml::from_str(toml_str).map_err(|e| CoreError::Automation(format!("TOML parse error: {e}")))
}

/// Validate an automation rule (semantic checks beyond TOML syntax).
pub fn validate_automation(rule: &AutomationRule) -> Result<()> {
    if rule.name.trim().is_empty() {
        return Err(CoreError::Automation(
            "automation name cannot be empty".into(),
        ));
    }
    match &rule.trigger {
        Trigger::FileChange { paths, debounce_ms } => {
            if paths.is_empty() {
                return Err(CoreError::Automation(
                    "file_change trigger requires at least one path".into(),
                ));
            }
            if *debounce_ms == 0 {
                return Err(CoreError::Automation("debounce_ms must be > 0".into()));
            }
        }
        Trigger::Schedule { cron, .. } => {
            if cron.trim().is_empty() {
                return Err(CoreError::Automation(
                    "cron expression cannot be empty".into(),
                ));
            }
            // Basic cron validation (5 or 6 fields)
            let fields: Vec<&str> = cron.split_whitespace().collect();
            if !(5..=6).contains(&fields.len()) {
                return Err(CoreError::Automation(
                    "invalid cron expression (expected 5 or 6 fields)".into(),
                ));
            }
        }
        Trigger::LogPattern { pattern, source } => {
            if pattern.is_empty() || source.is_empty() {
                return Err(CoreError::Automation(
                    "log_pattern requires pattern and source".into(),
                ));
            }
        }
        Trigger::ProcessExit { name } => {
            if name.is_empty() {
                return Err(CoreError::Automation(
                    "process_exit requires a process name".into(),
                ));
            }
        }
        Trigger::Webhook { path, .. } => {
            if path.is_empty() {
                return Err(CoreError::Automation("webhook requires a path".into()));
            }
        }
    }

    if let Some(cond) = &rule.condition {
        if cond.command.trim().is_empty() {
            return Err(CoreError::Automation(
                "condition command cannot be empty".into(),
            ));
        }
    }

    if rule.action.skill.trim().is_empty() {
        return Err(CoreError::Automation("action skill cannot be empty".into()));
    }

    Ok(())
}

/// Load all automation rules from a directory.
pub async fn load_automations_from_dir(
    dir: impl AsRef<std::path::Path>,
) -> Result<Vec<AutomationRule>> {
    let mut rules = Vec::new();
    let dir = dir.as_ref();
    if !dir.exists() {
        return Ok(rules);
    }

    let mut entries = tokio::fs::read_dir(dir)
        .await
        .map_err(|e| CoreError::Automation(format!("read dir: {e}")))?;

    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|e| CoreError::Automation(format!("dir entry: {e}")))?
    {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("toml") {
            let content = tokio::fs::read_to_string(&path)
                .await
                .map_err(|e| CoreError::Automation(format!("read {}: {e}", path.display())))?;
            match parse_automation(&content) {
                Ok(rule) => {
                    validate_automation(&rule)?;
                    rules.push(rule);
                }
                Err(e) => {
                    eprintln!(
                        "warning: failed to parse automation {}: {}",
                        path.display(),
                        e
                    );
                }
            }
        }
    }

    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_TOML: &str = r#"
name = "watch-rust-tests"
enabled = true
profile = "dev"

[trigger]
type = "file_change"
paths = ["crates/**/*.rs"]
debounce_ms = 1500

[condition]
command = "cargo test --quiet"
run_on_nonzero_exit = true

[action]
skill = "rust-debugger"
prompt = "Analyze failing tests, fix on isolated worktree, produce diff."

[limits]
cooldown_sec = 300
max_retries = 3
daily_token_budget = 150000
"#;

    #[test]
    fn parses_valid_automation() {
        let rule = parse_automation(VALID_TOML).unwrap();
        assert_eq!(rule.name, "watch-rust-tests");
        assert!(rule.enabled);
        assert_eq!(rule.profile, "dev");
        assert!(matches!(rule.trigger, Trigger::FileChange { .. }));
        assert!(rule.condition.is_some());
        assert_eq!(rule.action.skill, "rust-debugger");
    }

    #[test]
    fn validates_required_fields() {
        let invalid = r#"
name = ""
enabled = true
profile = "dev"
[trigger]
type = "file_change"
paths = []
debounce_ms = 1500
[action]
skill = "x"
prompt = "y"
[limits]
cooldown_sec = 1
max_retries = 1
daily_token_budget = 1
"#;
        let rule = parse_automation(invalid).unwrap();
        assert!(validate_automation(&rule).is_err());
    }
}
