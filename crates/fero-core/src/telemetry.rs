//! Production-grade structured JSONL telemetry, secret redaction, panic hook, and log reader.
//!
//! "Log everything, leak nothing":
//! - Rotating daily/size-capped JSONL logs under `<workspace>/.fero/state/logs/fero-YYYY-MM-DD.jsonl`
//!   and `~/.fero/logs/fero-YYYY-MM-DD.jsonl`.
//! - Central secret redaction before writing to disk or exposing via RPC/UI.
//! - Custom panic hook logging location, message, and backtrace to the log file.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Maximum bytes per daily log file before rotating to `.1.jsonl`.
const MAX_LOG_FILE_BYTES: u64 = 10 * 1024 * 1024; // 10 MiB

/// Global dynamic secret values (loaded from env / secrets store / SecretVault) to redact.
static DYNAMIC_SECRETS: OnceLock<RwLock<HashSet<String>>> = OnceLock::new();
/// Global telemetry sink for panic hook and cross-module structured logging.
static GLOBAL_LOGGER: OnceLock<RwLock<Option<Arc<TelemetryLogger>>>> = OnceLock::new();
/// Compiled regex patterns for common API keys and bearer tokens.
static SECRET_PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();

fn secret_patterns() -> &'static [(Regex, &'static str)] {
    SECRET_PATTERNS.get_or_init(|| {
        let specs: &[(&str, &str)] = &[
            (r"sk-ant-[A-Za-z0-9_-]{12,}", "[REDACTED:anthropic_key]"),
            (r"sk-or-v1-[A-Za-z0-9_-]{12,}", "[REDACTED:openrouter_key]"),
            (r"sk-[A-Za-z0-9_-]{12,}", "[REDACTED:api_key]"),
            (r"AIza[0-9A-Za-z_-]{20,}", "[REDACTED:gemini_key]"),
            (r"xai-[A-Za-z0-9_-]{12,}", "[REDACTED:xai_key]"),
            (r"gsk_[A-Za-z0-9_-]{12,}", "[REDACTED:groq_key]"),
            (r"gh[pousr]_[A-Za-z0-9_]{20,}", "[REDACTED:github_token]"),
            (
                r"(?i)(Bearer\s+)[A-Za-z0-9._\-/+=]{8,}",
                "${1}[REDACTED:bearer]",
            ),
            (
                r"(?i)(x-api-key\s*[:=]\s*)[A-Za-z0-9._\-/+=]{8,}",
                "${1}[REDACTED:api_key]",
            ),
            (
                r"(?i)(x-goog-api-key\s*[:=]\s*)[A-Za-z0-9._\-/+=]{8,}",
                "${1}[REDACTED:api_key]",
            ),
            (
                r"(?i)([?&]key=)[A-Za-z0-9._\-/+=]{8,}",
                "${1}[REDACTED:key]",
            ),
        ];
        specs
            .iter()
            .filter_map(|(pat, repl)| Regex::new(pat).ok().map(|re| (re, *repl)))
            .collect()
    })
}

fn dynamic_secrets() -> &'static RwLock<HashSet<String>> {
    DYNAMIC_SECRETS.get_or_init(|| RwLock::new(HashSet::new()))
}

/// Register a known secret value so it is always redacted from logs, errors, and UI telemetry.
pub fn register_secret_for_redaction(secret: &str) {
    let trimmed = secret.trim();
    if trimmed.len() < 6 {
        return;
    }
    if let Ok(mut guard) = dynamic_secrets().write() {
        guard.insert(trimmed.to_string());
    }
}

/// Redact any API keys, bearer tokens, or registered secrets from arbitrary text.
pub fn redact_secrets(input: &str) -> String {
    let mut out = input.to_string();
    for (re, replacement) in secret_patterns() {
        out = re.replace_all(&out, *replacement).into_owned();
    }
    if let Ok(guard) = dynamic_secrets().read() {
        for secret in guard.iter() {
            if !secret.is_empty() && out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), "[REDACTED:secret]");
            }
        }
    }
    out
}

/// Recursively redact secrets in a JSON value.
pub fn redact_json(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(redact_secrets(s)),
        Value::Array(arr) => Value::Array(arr.iter().map(redact_json).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                let kl = k.to_ascii_lowercase();
                if kl.contains("api_key")
                    || kl.contains("apikey")
                    || kl.contains("authorization")
                    || kl.contains("secret")
                    || kl == "token"
                    || kl == "password"
                {
                    out.insert(k.clone(), Value::String("[REDACTED]".into()));
                } else {
                    out.insert(k.clone(), redact_json(v));
                }
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// A single structured log record written as one JSONL line.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredLogRecord {
    pub timestamp: String,
    pub level: String,
    pub target: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
}

/// Rotating JSONL telemetry logger for a workspace (and optional global mirror).
#[derive(Clone)]
pub struct TelemetryLogger {
    log_dir: PathBuf,
    write_lock: Arc<Mutex<()>>,
}

impl TelemetryLogger {
    pub fn new(log_dir: impl Into<PathBuf>) -> Self {
        let dir = log_dir.into();
        let _ = fs::create_dir_all(&dir);
        Self {
            log_dir: dir,
            write_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn for_workspace(state_dir: &Path) -> Self {
        Self::new(state_dir.join("logs"))
    }

    pub fn global() -> Option<Self> {
        crate::config::resolve_fero_home().map(|h| Self::new(h.join(".fero").join("logs")))
    }

    pub fn log_dir(&self) -> &Path {
        &self.log_dir
    }

    pub fn current_log_file(&self) -> PathBuf {
        let date = Utc::now().format("%Y-%m-%d");
        self.log_dir.join(format!("fero-{date}.jsonl"))
    }

    /// Write a structured record atomically with secret redaction and size rotation.
    pub fn record(&self, mut rec: StructuredLogRecord) {
        rec.message = redact_secrets(&rec.message);
        if let Some(extra) = rec.extra.take() {
            rec.extra = Some(redact_json(&extra));
        }
        let Ok(line) = serde_json::to_string(&rec) else {
            return;
        };
        let Ok(_guard) = self.write_lock.lock() else {
            return;
        };
        let _ = fs::create_dir_all(&self.log_dir);
        let path = self.current_log_file();
        if let Ok(meta) = fs::metadata(&path) {
            if meta.len() >= MAX_LOG_FILE_BYTES {
                let rotated = self.log_dir.join(format!(
                    "fero-{}-{}.jsonl",
                    Utc::now().format("%Y-%m-%d"),
                    Utc::now().timestamp()
                ));
                let _ = fs::rename(&path, rotated);
            }
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(file, "{line}");
        }
    }

    pub fn log(&self, level: &str, target: &str, message: impl Into<String>, extra: Option<Value>) {
        self.record(StructuredLogRecord {
            timestamp: Utc::now().to_rfc3339(),
            level: level.to_ascii_lowercase(),
            target: target.to_string(),
            message: message.into(),
            session_id: None,
            turn_id: None,
            request_id: None,
            provider: None,
            model: None,
            duration_ms: None,
            extra,
        });
    }

    /// Read the most recent `limit` log records matching optional filters.
    pub fn tail(
        &self,
        limit: usize,
        level_filter: Option<&str>,
        component_filter: Option<&str>,
        search: Option<&str>,
    ) -> Vec<StructuredLogRecord> {
        let mut files: Vec<PathBuf> = fs::read_dir(&self.log_dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
            .collect();
        files.sort();
        files.reverse();

        let level_lc = level_filter
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s != "all");
        let comp_lc = component_filter
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s != "all");
        let search_lc = search
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let mut results = Vec::new();
        for file in files {
            let Ok(content) = fs::read_to_string(&file) else {
                continue;
            };
            for line in content.lines().rev() {
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(rec) = serde_json::from_str::<StructuredLogRecord>(line) else {
                    continue;
                };
                if let Some(ref lvl) = level_lc {
                    if rec.level.to_ascii_lowercase() != *lvl {
                        continue;
                    }
                }
                if let Some(ref comp) = comp_lc {
                    if !rec.target.to_ascii_lowercase().contains(comp) {
                        continue;
                    }
                }
                if let Some(ref q) = search_lc {
                    let hay = format!(
                        "{} {} {} {}",
                        rec.target,
                        rec.message,
                        rec.provider.as_deref().unwrap_or(""),
                        rec.model.as_deref().unwrap_or("")
                    )
                    .to_ascii_lowercase();
                    if !hay.contains(q) {
                        continue;
                    }
                }
                results.push(rec);
                if results.len() >= limit {
                    break;
                }
            }
            if results.len() >= limit {
                break;
            }
        }
        results.reverse();
        results
    }

    /// Export recent logs as a JSONL string (redacted).
    pub fn export_jsonl(&self, limit: usize) -> String {
        let records = self.tail(limit, None, None, None);
        let mut out = String::new();
        for rec in records {
            if let Ok(line) = serde_json::to_string(&rec) {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out
    }
}

/// Set the process-wide telemetry logger (used by panic hooks and helper macros).
pub fn set_global_logger(logger: Arc<TelemetryLogger>) {
    let lock = GLOBAL_LOGGER.get_or_init(|| RwLock::new(None));
    if let Ok(mut guard) = lock.write() {
        *guard = Some(logger);
    }
}

/// Emit a record to the process-wide telemetry logger if initialized.
pub fn emit_global(rec: StructuredLogRecord) {
    if let Some(lock) = GLOBAL_LOGGER.get() {
        if let Ok(guard) = lock.read() {
            if let Some(ref logger) = *guard {
                logger.record(rec);
            }
        }
    }
}

/// Install a custom panic hook that logs full panic location, message, and backtrace
/// to the structured JSONL log file before exiting cleanly.
pub fn install_panic_hook(component: &'static str) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".into());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".into()
        };
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let rec = StructuredLogRecord {
            timestamp: Utc::now().to_rfc3339(),
            level: "error".into(),
            target: format!("{component}::panic"),
            message: format!("PANIC at {location}: {payload}"),
            session_id: None,
            turn_id: None,
            request_id: None,
            provider: None,
            model: None,
            duration_ms: None,
            extra: Some(serde_json::json!({
                "location": location,
                "backtrace": backtrace,
            })),
        };
        emit_global(rec.clone());
        if let Some(global) = TelemetryLogger::global() {
            global.record(rec);
        }
        prev(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn redacts_api_keys_and_registered_secrets() {
        register_secret_for_redaction("my-super-vault-secret-999");
        let raw = "Authorization: Bearer sk-secret-test-1234567890abcdef and x-api-key: sk-ant-abcdef1234567890 and key=AIzaSyDummyKey123456789012345 and my-super-vault-secret-999";
        let clean = redact_secrets(raw);
        assert!(!clean.contains("sk-secret-test-1234567890abcdef"));
        assert!(!clean.contains("sk-ant-abcdef1234567890"));
        assert!(!clean.contains("AIzaSyDummyKey123456789012345"));
        assert!(!clean.contains("my-super-vault-secret-999"));
        assert!(clean.contains("[REDACTED"));
    }

    #[test]
    fn writes_and_tails_structured_jsonl_without_leaking_secrets() {
        let tmp = TempDir::new().unwrap();
        let logger = TelemetryLogger::new(tmp.path().join("logs"));
        logger.record(StructuredLogRecord {
            timestamp: Utc::now().to_rfc3339(),
            level: "info".into(),
            target: "llm::request".into(),
            message: "Completed request with key sk-secret-test-1234567890".into(),
            session_id: Some("sess-1".into()),
            turn_id: Some("1".into()),
            request_id: None,
            provider: Some("openai".into()),
            model: Some("gpt-4o".into()),
            duration_ms: Some(142),
            extra: Some(serde_json::json!({
                "api_key": "sk-secret-test-1234567890",
                "ttft_ms": 48,
                "status": 200
            })),
        });

        let entries = logger.tail(10, Some("info"), Some("llm"), None);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].duration_ms, Some(142));
        assert!(!entries[0].message.contains("sk-secret-test-1234567890"));
        let raw_file = std::fs::read_to_string(logger.current_log_file()).unwrap();
        assert!(!raw_file.contains("sk-secret-test-1234567890"));
    }
}
