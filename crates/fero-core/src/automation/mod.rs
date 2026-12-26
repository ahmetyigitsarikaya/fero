//! Automation module exports (schema, cron matcher, and zero-token engine).

pub mod cron;
pub mod engine;
pub mod schema;

pub use engine::{AutomationEngine, AutomationStatusEntry, TriggerOutcome};
pub use schema::{
    load_automations_from_dir, parse_automation, validate_automation, Action, AutomationRule,
    Condition, Limits, Trigger,
};
