//! Permission Gate (profile matrix) and Secret Vault (env filtering).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock as StdRwLock};

use fero_protocol::{ActionKind, PermissionDecision, PermissionProfile};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::error::Result;

const GLOBAL_KILL_BLOCK_MSG: &str = "Global process-kill commands are blocked to protect unrelated system processes. Use terminal_stop(task_id) or target only the specific PID started by this session.";

/// Check whether a shell command attempts a global/name-based process kill
/// (`taskkill /IM`, `Stop-Process -Name`, `pkill`, `killall`, etc.).
///
/// Returns `Some(reason)` with an actionable message if blocked, or `None` if safe.
pub fn check_dangerous_global_kill(cmd: &str) -> Option<String> {
    // Split on shell command separators so chained or piped invocations are each inspected.
    let segments = split_shell_segments(cmd);
    for segment in segments {
        let tokens: Vec<String> = segment
            .split_whitespace()
            .map(|t| {
                t.trim_matches(|c| matches!(c, '"' | '\'' | '(' | ')' | '{' | '}'))
                    .to_ascii_lowercase()
            })
            .filter(|t| !t.is_empty())
            .collect();

        if tokens.is_empty() {
            continue;
        }

        for (idx, tok) in tokens.iter().enumerate() {
            let bin = command_basename(tok);
            match bin {
                "pkill" | "killall" => {
                    return Some(GLOBAL_KILL_BLOCK_MSG.to_string());
                }
                "taskkill" | "taskkill.exe" => {
                    let has_im = tokens[idx + 1..].iter().any(|arg| {
                        arg == "/im"
                            || arg == "-im"
                            || arg.starts_with("/im:")
                            || arg.starts_with("-im:")
                    });
                    if has_im {
                        return Some(GLOBAL_KILL_BLOCK_MSG.to_string());
                    }
                }
                "stop-process" | "spps" => {
                    let has_name = tokens[idx + 1..].iter().any(|arg| {
                        arg == "-name"
                            || arg == "-processname"
                            || arg.starts_with("-name:")
                            || arg.starts_with("-processname:")
                    });
                    if has_name {
                        return Some(GLOBAL_KILL_BLOCK_MSG.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn split_shell_segments(cmd: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let mut start = 0;
    let bytes = cmd.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if matches!(b, b';' | b'|' | b'&' | b'\n' | b'\r') {
            if i > start {
                segments.push(&cmd[start..i]);
            }
            // Skip `&&` or `||` second byte cleanly.
            if i + 1 < bytes.len() && (b == b'&' || b == b'|') && bytes[i + 1] == b {
                i += 1;
            }
            start = i + 1;
        }
        i += 1;
    }
    if start < cmd.len() {
        segments.push(&cmd[start..]);
    }
    segments
}

fn command_basename(token: &str) -> &str {
    token.rsplit(['/', '\\']).next().unwrap_or(token)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistentPermissionsFile {
    #[serde(default)]
    allow_always: Vec<PersistentPermissionRule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistentPermissionRule {
    pub action: String,
    pub target: String,
}

/// PermissionGate evaluates (profile, action, target) against the policy matrix.
#[derive(Clone)]
pub struct PermissionGate {
    /// Sync RwLock for tiny Copy value — never panics inside Tokio runtime.
    profile: Arc<StdRwLock<PermissionProfile>>,
    // Session-scoped remember rules: (action, target) -> Allow
    remembers: Arc<RwLock<HashMap<(ActionKind, String), bool>>>,
    // Persistent allow_always rules loaded from `.fero/permissions.toml`
    persistent_path: Option<PathBuf>,
    persistent_allows: Arc<RwLock<HashMap<(String, String), bool>>>,
}

impl PermissionGate {
    pub fn new(default_profile: PermissionProfile) -> Self {
        Self {
            profile: Arc::new(StdRwLock::new(default_profile)),
            remembers: Arc::new(RwLock::new(HashMap::new())),
            persistent_path: None,
            persistent_allows: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn with_permissions_file(mut self, fero_dir: &Path) -> Self {
        let path = fero_dir.join("permissions.toml");
        let mut map = HashMap::new();
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(file) = toml::from_str::<PersistentPermissionsFile>(&text) {
                for rule in file.allow_always {
                    map.insert((rule.action, rule.target), true);
                }
            }
        }
        self.persistent_path = Some(path);
        self.persistent_allows = Arc::new(RwLock::new(map));
        self
    }

    pub fn current_profile(&self) -> PermissionProfile {
        self.profile
            .read()
            .map(|g| *g)
            .unwrap_or(PermissionProfile::Safe)
    }

    pub async fn current_profile_async(&self) -> PermissionProfile {
        self.current_profile()
    }

    pub async fn set_profile_async(&self, profile: PermissionProfile) {
        if let Ok(mut g) = self.profile.write() {
            *g = profile;
        }
        self.remembers.write().await.clear();
    }

    pub fn set_profile(&self, profile: PermissionProfile) {
        if let Ok(mut g) = self.profile.write() {
            *g = profile;
        }
        if let Ok(mut rem) = self.remembers.try_write() {
            rem.clear();
        }
    }

    /// Evaluate an action against the current profile.
    /// Returns Allow / RequireApproval / Deny.
    pub async fn evaluate(&self, action: ActionKind, target: &str) -> Result<PermissionDecision> {
        if action == ActionKind::RunShell {
            if let Some(reason) = check_dangerous_global_kill(target) {
                return Ok(PermissionDecision::Deny { reason });
            }
        }

        let profile = self.current_profile();

        // Check persistent allow_always rules first
        let action_key = format!("{action:?}");
        if self
            .persistent_allows
            .read()
            .await
            .get(&(action_key, target.to_string()))
            .copied()
            .unwrap_or(false)
        {
            return Ok(PermissionDecision::Allow);
        }

        // Check session-scoped remember next
        if let Some(allowed) = self
            .remembers
            .read()
            .await
            .get(&(action, target.to_string()))
        {
            return Ok(if *allowed {
                PermissionDecision::Allow
            } else {
                PermissionDecision::Deny {
                    reason: "remembered denial".into(),
                }
            });
        }

        let decision = match profile {
            PermissionProfile::Safe => Self::decide_safe(action, target),
            PermissionProfile::Dev => Self::decide_dev(action, target),
            PermissionProfile::Turbo => Self::decide_turbo(action),
        };

        Ok(decision)
    }

    /// Record a session-scoped remember decision.
    pub async fn remember(&self, action: ActionKind, target: &str, allowed: bool) {
        self.remembers
            .write()
            .await
            .insert((action, target.to_string()), allowed);
    }

    /// Persist an `AllowAlways` rule into `.fero/permissions.toml` and activate it immediately.
    pub async fn remember_always(&self, action: ActionKind, target: &str) -> Result<()> {
        let action_key = format!("{action:?}");
        let _ = self.add_persistent_rule(&action_key, target).await?;
        Ok(())
    }

    /// List all persisted `AllowAlways` rules sorted deterministically.
    pub async fn list_persistent_rules(&self) -> Vec<PersistentPermissionRule> {
        let mut rules: Vec<PersistentPermissionRule> = self
            .persistent_allows
            .read()
            .await
            .keys()
            .map(|(a, t)| PersistentPermissionRule {
                action: a.clone(),
                target: t.clone(),
            })
            .collect();
        rules.sort_by(|a, b| {
            a.action
                .cmp(&b.action)
                .then_with(|| a.target.cmp(&b.target))
        });
        rules
    }

    /// Add a persistent `AllowAlways` rule by action name & target and write `.fero/permissions.toml` atomically.
    pub async fn add_persistent_rule(
        &self,
        action: &str,
        target: &str,
    ) -> Result<Vec<PersistentPermissionRule>> {
        let action = action.trim().to_string();
        let target = target.trim().to_string();
        let rules = {
            let mut guard = self.persistent_allows.write().await;
            guard.insert((action, target), true);
            let mut list: Vec<PersistentPermissionRule> = guard
                .keys()
                .map(|(a, t)| PersistentPermissionRule {
                    action: a.clone(),
                    target: t.clone(),
                })
                .collect();
            list.sort_by(|a, b| {
                a.action
                    .cmp(&b.action)
                    .then_with(|| a.target.cmp(&b.target))
            });
            list
        };
        if let Some(ref path) = self.persistent_path {
            let file = PersistentPermissionsFile {
                allow_always: rules.clone(),
            };
            if let Ok(serialized) = toml::to_string_pretty(&file) {
                let _ = crate::config::atomic_write_string(path, &serialized);
            }
        }
        Ok(rules)
    }

    /// Remove a persisted `AllowAlways` rule from memory and `.fero/permissions.toml`.
    pub async fn delete_persistent_rule(&self, action: &str, target: &str) -> Result<bool> {
        let (removed, rules) = {
            let mut guard = self.persistent_allows.write().await;
            let removed = guard
                .remove(&(action.trim().to_string(), target.trim().to_string()))
                .is_some();
            let mut list: Vec<PersistentPermissionRule> = guard
                .keys()
                .map(|(a, t)| PersistentPermissionRule {
                    action: a.clone(),
                    target: t.clone(),
                })
                .collect();
            list.sort_by(|a, b| {
                a.action
                    .cmp(&b.action)
                    .then_with(|| a.target.cmp(&b.target))
            });
            (removed, list)
        };
        if removed {
            if let Some(ref path) = self.persistent_path {
                let file = PersistentPermissionsFile {
                    allow_always: rules,
                };
                if let Ok(serialized) = toml::to_string_pretty(&file) {
                    let _ = crate::config::atomic_write_string(path, &serialized);
                }
            }
        }
        Ok(removed)
    }

    fn is_brain_readonly_mcp_tool(target: &str) -> bool {
        let lower = target.to_ascii_lowercase();
        let tool_name = lower.rsplit(':').next().unwrap_or(&lower);
        matches!(
            tool_name,
            "search_memory"
                | "list_memories"
                | "get_memory"
                | "recall_project"
                | "get_audit_history"
        ) || tool_name.starts_with("recall_")
            || tool_name.starts_with("query_")
    }

    fn is_brain_write_mcp_tool(target: &str) -> bool {
        let lower = target.to_ascii_lowercase();
        let tool_name = lower.rsplit(':').next().unwrap_or(&lower);
        matches!(tool_name, "save_memory" | "update_memory" | "link_memories")
    }

    fn decide_safe(action: ActionKind, target: &str) -> PermissionDecision {
        match action {
            ActionKind::ReadFile | ActionKind::AstQuery => PermissionDecision::Allow,
            ActionKind::McpCall if Self::is_brain_readonly_mcp_tool(target) => {
                PermissionDecision::Allow
            }
            _ => PermissionDecision::RequireApproval,
        }
    }

    fn decide_dev(action: ActionKind, target: &str) -> PermissionDecision {
        match action {
            ActionKind::ReadFile | ActionKind::AstQuery | ActionKind::WriteFileWorkspace => {
                PermissionDecision::Allow
            }
            ActionKind::RunShell => {
                if Self::is_dev_readonly_shell_allowed(target) {
                    PermissionDecision::Allow
                } else {
                    PermissionDecision::RequireApproval
                }
            }
            ActionKind::McpCall
                if Self::is_brain_readonly_mcp_tool(target)
                    || Self::is_brain_write_mcp_tool(target) =>
            {
                PermissionDecision::Allow
            }
            ActionKind::RunPythonTool
            | ActionKind::NetworkRequest
            | ActionKind::McpCall
            | ActionKind::WriteFileExternal => PermissionDecision::RequireApproval,
        }
    }

    /// Strict read-only shell allowlist for `Dev` mode.
    /// Rejects any command containing chaining, redirection, or subshell metacharacters.
    pub fn is_dev_readonly_shell_allowed(command: &str) -> bool {
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return false;
        }
        // Reject any shell chaining, redirection, or subshell metacharacters
        const FORBIDDEN_SEQUENCES: &[&str] = &["&&", "||", "$(", "\n", "\r"];
        if FORBIDDEN_SEQUENCES.iter().any(|seq| trimmed.contains(seq)) {
            return false;
        }
        if trimmed
            .chars()
            .any(|c| matches!(c, ';' | '|' | '>' | '<' | '`'))
        {
            return false;
        }

        let mut parts = trimmed.split_whitespace();
        let Some(cmd) = parts.next() else {
            return false;
        };
        let sub = parts.next().unwrap_or("");

        match cmd {
            "ls" | "dir" | "pwd" | "rg" | "which" | "where" => true,
            "git" => matches!(
                sub,
                "status" | "diff" | "log" | "show" | "branch" | "rev-parse"
            ),
            "cargo" => matches!(sub, "check" | "test" | "clippy" | "fmt" | "metadata"),
            _ => false,
        }
    }

    fn decide_turbo(action: ActionKind) -> PermissionDecision {
        // Turbo allows everything; the safety valve is pre-action snapshot (handled by caller)
        let _ = action;
        PermissionDecision::Allow
    }
}

/// SecretVault filters environment variables passed to child processes.
/// Only explicitly declared keys + essential OS vars are allowed through.
#[derive(Clone, Debug, Default)]
pub struct SecretVault {
    // Global allowlist (can be extended by capabilities at registration)
    allowlist: Arc<RwLock<HashMap<String, Vec<String>>>>, // capability_id -> env keys
}

impl SecretVault {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register the required env keys for a capability (called during indexing).
    pub async fn register_capability_env(&self, capability_id: &str, keys: Vec<String>) {
        self.allowlist
            .write()
            .await
            .insert(capability_id.to_string(), keys);
    }

    /// Build the environment for a child process.
    /// Starts from a clean slate, adds essential OS vars + capability-specific keys.
    pub async fn build_env(&self, capability_id: Option<&str>) -> HashMap<String, String> {
        let mut env = HashMap::new();

        // Essential OS runtime vars (always allowed; includes Windows shell/tool essentials)
        let essential = [
            "PATH",
            "PATHEXT",
            "COMSPEC",
            "WINDIR",
            "SYSTEMROOT",
            "HOME",
            "USERPROFILE",
            "USERNAME",
            "APPDATA",
            "LOCALAPPDATA",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "TEMP",
            "TMP",
            "UV_CACHE_DIR",
            "CARGO_HOME",
            "RUSTUP_HOME",
        ];
        for key in essential {
            if let Ok(val) = std::env::var(key) {
                env.insert(key.to_string(), val);
            }
        }

        // Capability-specific declared keys
        if let Some(id) = capability_id {
            if let Some(keys) = self.allowlist.read().await.get(id) {
                for key in keys {
                    if let Ok(val) = std::env::var(key) {
                        env.insert(key.clone(), val);
                    }
                }
            }
        }

        env
    }

    /// Apply the vault to a `tokio::process::Command`.
    pub async fn apply_to_command(
        &self,
        cmd: &mut tokio::process::Command,
        capability_id: Option<&str>,
    ) {
        let env = self.build_env(capability_id).await;
        cmd.env_clear();
        for (k, v) in env {
            cmd.env(k, v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fero_protocol::PermissionProfile;

    #[tokio::test]
    async fn safe_profile_allows_read_only() {
        let gate = PermissionGate::new(PermissionProfile::Safe);
        assert!(matches!(
            gate.evaluate(ActionKind::ReadFile, "src/main.rs")
                .await
                .unwrap(),
            PermissionDecision::Allow
        ));
        assert!(matches!(
            gate.evaluate(ActionKind::RunShell, "cargo test")
                .await
                .unwrap(),
            PermissionDecision::RequireApproval
        ));
    }

    #[tokio::test]
    async fn dev_profile_allows_workspace_write() {
        let gate = PermissionGate::new(PermissionProfile::Dev);
        assert!(matches!(
            gate.evaluate(ActionKind::WriteFileWorkspace, "src/lib.rs")
                .await
                .unwrap(),
            PermissionDecision::Allow
        ));
    }

    #[tokio::test]
    async fn turbo_profile_allows_all() {
        let gate = PermissionGate::new(PermissionProfile::Turbo);
        for action in ActionKind::all() {
            assert!(matches!(
                gate.evaluate(action, "target").await.unwrap(),
                PermissionDecision::Allow
            ));
        }
    }

    #[tokio::test]
    async fn session_remember_overrides() {
        let gate = PermissionGate::new(PermissionProfile::Safe);
        gate.remember(ActionKind::RunShell, "cargo test", true)
            .await;
        assert!(matches!(
            gate.evaluate(ActionKind::RunShell, "cargo test")
                .await
                .unwrap(),
            PermissionDecision::Allow
        ));
    }

    #[tokio::test]
    async fn secret_vault_excludes_undeclared_secrets() {
        std::env::set_var("SECRET_TOKEN", "shh");
        std::env::set_var("API_KEY", "declared");

        let vault = SecretVault::new();
        vault
            .register_capability_env("tool:echo", vec!["API_KEY".into()])
            .await;

        let env = vault.build_env(Some("tool:echo")).await;
        assert!(!env.contains_key("SECRET_TOKEN"));
        assert_eq!(env.get("API_KEY"), Some(&"declared".to_string()));
    }

    #[tokio::test]
    async fn dev_shell_allowlist_permits_readonly_and_blocks_injection() {
        let gate = PermissionGate::new(PermissionProfile::Dev);
        for safe_cmd in [
            "git status",
            "git diff --stat",
            "git log -n 5",
            "cargo check --workspace",
            "cargo test",
            "ls -la",
            "dir",
            "pwd",
            "rg fn crates",
        ] {
            assert!(
                matches!(
                    gate.evaluate(ActionKind::RunShell, safe_cmd).await.unwrap(),
                    PermissionDecision::Allow
                ),
                "expected Allow for `{safe_cmd}`"
            );
        }

        for unsafe_cmd in [
            "git status && rm -rf .",
            "git status || echo pwn",
            "git status; whoami",
            "git status | more",
            "git log > out.txt",
            "cat < secret.txt",
            "echo `whoami`",
            "echo $(whoami)",
            "git status\nrm -rf .",
            "rm -rf target",
            "powershell -Command Stop-Process",
        ] {
            assert!(
                matches!(
                    gate.evaluate(ActionKind::RunShell, unsafe_cmd)
                        .await
                        .unwrap(),
                    PermissionDecision::RequireApproval
                ),
                "expected RequireApproval for `{unsafe_cmd}`"
            );
        }
    }

    #[tokio::test]
    async fn global_process_kill_commands_are_blocked_across_profiles() {
        for blocked in [
            "taskkill /IM node.exe",
            "taskkill /F /IM node.exe",
            "taskkill.exe /f /im python.exe",
            "Stop-Process -Name node",
            "powershell -Command \"Stop-Process -Name node -Force\"",
            "pkill -f node",
            "pkill python",
            "killall node",
            "npm run build && pkill -f node",
        ] {
            let reason = check_dangerous_global_kill(blocked)
                .unwrap_or_else(|| panic!("expected `{blocked}` to be blocked"));
            assert!(reason.contains("terminal_stop(task_id)"));

            let turbo_gate = PermissionGate::new(PermissionProfile::Turbo);
            assert!(
                matches!(
                    turbo_gate
                        .evaluate(ActionKind::RunShell, blocked)
                        .await
                        .unwrap(),
                    PermissionDecision::Deny { .. }
                ),
                "expected Turbo gate to Deny `{blocked}`"
            );
        }

        for allowed in [
            "taskkill /F /T /PID 12345",
            "Stop-Process -Id 12345",
            "npm test",
            "cargo test -p fero-core",
        ] {
            assert!(
                check_dangerous_global_kill(allowed).is_none(),
                "expected `{allowed}` to be allowed"
            );
        }
    }
}
