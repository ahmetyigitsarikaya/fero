//! Unified tool execution engine with scope-based capability and path-ownership enforcement.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use fero_protocol::CapabilityTag;
use serde_json::Value;

use crate::error::{CoreError, Result};
use crate::tool_platform::{builtin_tool_capability, CapabilityProfile, CapabilityToolRegistry};
use crate::tools::ToolOutput;

const ALL_CAPABILITIES: &[CapabilityTag] = &[
    CapabilityTag::FsRead,
    CapabilityTag::FsWrite,
    CapabilityTag::CodeSearch,
    CapabilityTag::Shell,
    CapabilityTag::HttpProbe,
    CapabilityTag::Timing,
    CapabilityTag::Planning,
    CapabilityTag::SubAgentControl,
    CapabilityTag::Memory,
    CapabilityTag::WebBrowse,
    CapabilityTag::Mcp,
    CapabilityTag::DesktopInteraction,
];

/// Execution scope defining workspace root, role capabilities, path ownership, and network policy.
#[derive(Debug, Clone)]
pub struct ExecutionScope {
    pub workspace_root: PathBuf,
    pub role: String,
    pub agent_id: String,
    pub owned_paths: Vec<String>,
    pub capability_profile: CapabilityProfile,
    pub extra_capabilities: Vec<CapabilityTag>,
    pub allow_external_http: bool,
}

impl ExecutionScope {
    /// Create an unrestricted scope for the primary agent with all capabilities enabled.
    pub fn main_agent(workspace_root: PathBuf, allow_external_http: bool) -> Self {
        let allowed_tags: HashSet<CapabilityTag> = ALL_CAPABILITIES.iter().copied().collect();
        Self {
            workspace_root,
            role: "main".to_string(),
            agent_id: "main".to_string(),
            owned_paths: Vec::new(),
            capability_profile: CapabilityProfile { allowed_tags },
            extra_capabilities: Vec::new(),
            allow_external_http,
        }
    }

    /// Create a role-scoped worker execution scope with optional path ownership and extra capabilities.
    pub fn for_worker(
        workspace_root: PathBuf,
        role: &str,
        owned_paths: Vec<String>,
        extra_capabilities: Vec<CapabilityTag>,
        allow_external_http: bool,
    ) -> Self {
        Self {
            workspace_root,
            role: role.to_string(),
            agent_id: role.to_string(),
            owned_paths,
            capability_profile: CapabilityProfile::for_role(role),
            extra_capabilities,
            allow_external_http,
        }
    }

    /// Override the executing agent identifier associated with this scope.
    pub fn with_agent_id(mut self, agent_id: impl Into<String>) -> Self {
        let id = agent_id.into();
        if !id.trim().is_empty() {
            self.agent_id = id;
        }
        self
    }

    /// Return whether `tag` is permitted by this scope's profile or extra capabilities.
    pub fn allows_capability(&self, tag: CapabilityTag) -> bool {
        self.capability_profile.allows(tag) || self.extra_capabilities.contains(&tag)
    }

    /// Return whether `rel_path` is owned by this scope.
    ///
    /// When `owned_paths` is empty, all non-traversing workspace paths are permitted.
    /// Otherwise, `rel_path` must normalize cleanly without traversal (`..`) and match
    /// an owned path exactly or as a directory-component prefix.
    pub fn is_path_owned(&self, rel_path: &str) -> bool {
        if self.owned_paths.is_empty() {
            return true;
        }
        let Some(norm_target) = normalize_relative_path(rel_path, &self.workspace_root) else {
            return false;
        };
        if norm_target.is_empty() {
            return false;
        }
        for owned in &self.owned_paths {
            let Some(norm_owned) = normalize_relative_path(owned, &self.workspace_root) else {
                continue;
            };
            if norm_owned.is_empty() {
                return true;
            }
            if norm_target == norm_owned {
                return true;
            }
            if let Some(rest) = norm_target.strip_prefix(&norm_owned) {
                if rest.starts_with('/') {
                    return true;
                }
            }
        }
        false
    }
}

/// Normalize a workspace-relative (or workspace-internal absolute) path into forward-slash form,
/// rejecting `..` traversal and external absolute paths.
fn normalize_relative_path(raw: &str, workspace_root: &Path) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let candidate_path = Path::new(trimmed);
    let rel_str = if candidate_path.is_absolute() || candidate_path.has_root() {
        let stripped_candidate = crate::tools::strip_windows_verbatim_prefix(candidate_path);
        let ws_raw = crate::tools::strip_windows_verbatim_prefix(workspace_root);
        let ws_canon = workspace_root
            .canonicalize()
            .map(|p| crate::tools::strip_windows_verbatim_prefix(&p))
            .unwrap_or_else(|_| ws_raw.clone());

        let rel = stripped_candidate
            .strip_prefix(&ws_canon)
            .or_else(|_| stripped_candidate.strip_prefix(&ws_raw))
            .ok()?;
        rel.to_string_lossy().into_owned()
    } else {
        trimmed.to_string()
    };

    let unified = rel_str.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in unified.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains(':') {
            return None;
        }
        parts.push(seg);
    }

    // Also guard against OS-specific prefix/root/parent components.
    for comp in Path::new(&parts.join("/")).components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }

    Some(parts.join("/"))
}

/// Unified executor dispatching native core tools and pluggable `ToolProvider` capabilities
/// with identical policy enforcement for both main and sub-agents.
#[derive(Clone)]
pub struct UnifiedToolExecutor {
    registry: Arc<CapabilityToolRegistry>,
}

impl UnifiedToolExecutor {
    pub fn new(registry: Arc<CapabilityToolRegistry>) -> Self {
        Self { registry }
    }

    /// Return a reference to the underlying `CapabilityToolRegistry`.
    pub fn registry(&self) -> &Arc<CapabilityToolRegistry> {
        &self.registry
    }

    /// Check whether `tool_name` is permitted for `scope`, consulting registered plugin specs
    /// first and falling back to `builtin_tool_capability`.
    pub fn is_allowed(&self, scope: &ExecutionScope, tool_name: &str) -> bool {
        if let Some(plugin_cap) = self.plugin_capability(tool_name) {
            return scope.allows_capability(plugin_cap);
        }
        scope.allows_capability(builtin_tool_capability(tool_name))
    }

    fn plugin_capability(&self, tool_name: &str) -> Option<CapabilityTag> {
        self.registry
            .specs_for_role("main", ALL_CAPABILITIES)
            .into_iter()
            .find(|spec| spec.name == tool_name)
            .map(|spec| spec.capability)
    }

    fn ensure_allowed(&self, scope: &ExecutionScope, tool_name: &str) -> Result<()> {
        if !self.is_allowed(scope, tool_name) {
            return Err(CoreError::PermissionDenied(format!(
                "tool '{tool_name}' is not permitted for role '{}'",
                scope.role
            )));
        }
        Ok(())
    }

    fn ensure_path_owned(scope: &ExecutionScope, tool_name: &str, path: &str) -> Result<()> {
        if !scope.is_path_owned(path) {
            return Err(CoreError::PermissionDenied(format!(
                "{tool_name}: path '{path}' is outside owned_paths for role '{}'",
                scope.role
            )));
        }
        Ok(())
    }

    /// Execute a native core tool or registered `ToolProvider` plugin under `scope`.
    ///
    /// Returns:
    /// - `Ok(Some(output))` when handled by a native tool or registered plugin.
    /// - `Ok(None)` when the tool belongs to the higher-level runtime (e.g., `create_plan`,
    ///   `finish_task`, `spawn_subagent`, `run_shell`).
    /// - `Err(CoreError::PermissionDenied(_))` when blocked by capability profile or `owned_paths`.
    pub async fn execute(
        &self,
        scope: &ExecutionScope,
        tool_name: &str,
        args: &Value,
    ) -> Result<Option<ToolOutput>> {
        match tool_name {
            "read_file" => {
                self.ensure_allowed(scope, tool_name)?;
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let start_line = args
                    .get("start_line")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize);
                let end_line = args
                    .get("end_line")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize);
                crate::tools::read_file(&scope.workspace_root, path, start_line, end_line).map(Some)
            }
            "write_file" => {
                self.ensure_allowed(scope, tool_name)?;
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if path.trim().is_empty() {
                    return Err(CoreError::Config(
                        "write_file requires a non-empty 'path' argument".into(),
                    ));
                }
                Self::ensure_path_owned(scope, tool_name, path)?;
                let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
                crate::tools::write_file(&scope.workspace_root, path, content).map(Some)
            }
            "append_file" => {
                self.ensure_allowed(scope, tool_name)?;
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if path.trim().is_empty() {
                    return Err(CoreError::Config(
                        "append_file requires a non-empty 'path' argument".into(),
                    ));
                }
                Self::ensure_path_owned(scope, tool_name, path)?;
                let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
                crate::tools::append_file(&scope.workspace_root, path, content).map(Some)
            }
            "edit_file" => {
                self.ensure_allowed(scope, tool_name)?;
                let (path, old_text, new_text, replace_all) =
                    crate::tools::parse_edit_file_args(args)?;
                Self::ensure_path_owned(scope, tool_name, path)?;
                crate::tools::edit_file(
                    &scope.workspace_root,
                    path,
                    old_text,
                    new_text,
                    replace_all,
                )
                .map(Some)
            }
            "replace_lines" => {
                self.ensure_allowed(scope, tool_name)?;
                let (path, start_line, end_line, new_content, expected_anchor) =
                    crate::tools::parse_replace_lines_args(args)?;
                Self::ensure_path_owned(scope, tool_name, path)?;
                let val = crate::tools::replace_lines(
                    &scope.workspace_root,
                    path,
                    start_line,
                    end_line,
                    new_content,
                    expected_anchor,
                )?;
                Ok(Some(ToolOutput {
                    ok: true,
                    value: val,
                }))
            }
            "delete_file" => {
                self.ensure_allowed(scope, tool_name)?;
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if path.trim().is_empty() {
                    return Err(CoreError::Config(
                        "delete_file requires a non-empty 'path' argument".into(),
                    ));
                }
                Self::ensure_path_owned(scope, tool_name, path)?;
                crate::tools::delete_file(&scope.workspace_root, path).map(Some)
            }
            "list_dir" => {
                self.ensure_allowed(scope, tool_name)?;
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let depth = args.get("depth").and_then(|v| v.as_u64()).unwrap_or(2) as usize;
                let include_hidden = args
                    .get("include_hidden")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                crate::tools::list_dir_with_options(
                    &scope.workspace_root,
                    path,
                    depth,
                    include_hidden,
                )
                .map(Some)
            }
            "grep_search" => {
                self.ensure_allowed(scope, tool_name)?;
                let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
                let path = args.get("path").and_then(|v| v.as_str());
                let glob = args.get("glob").and_then(|v| v.as_str());
                let max_results = args
                    .get("max_results")
                    .or_else(|| args.get("limit"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(50) as usize;
                let case_insensitive = args
                    .get("case_insensitive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                crate::tools::grep_search_v2(
                    &scope.workspace_root,
                    pattern,
                    path,
                    glob,
                    max_results,
                    case_insensitive,
                )
                .map(Some)
            }
            "glob_files" => {
                self.ensure_allowed(scope, tool_name)?;
                let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("*");
                let path = args.get("path").and_then(|v| v.as_str());
                let max_results = args
                    .get("max_results")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(200) as usize;
                crate::tools::glob_files(&scope.workspace_root, pattern, path, max_results)
                    .map(Some)
            }
            "http_probe" => {
                self.ensure_allowed(scope, tool_name)?;
                let method = args.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
                let url = args.get("url").and_then(|v| v.as_str()).unwrap_or("");
                let headers = args.get("headers").and_then(|v| v.as_object());
                let body = args.get("body").and_then(|v| v.as_str());
                let timeout_ms = args
                    .get("timeout_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(10_000);
                crate::tools::http_probe(
                    method,
                    url,
                    headers,
                    body,
                    timeout_ms,
                    scope.allow_external_http,
                )
                .await
                .map(Some)
            }
            "wait_for_port" => {
                self.ensure_allowed(scope, tool_name)?;
                let host = args
                    .get("host")
                    .and_then(|v| v.as_str())
                    .unwrap_or("127.0.0.1");
                let port = args.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
                let timeout_secs = args
                    .get("timeout_secs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(15);
                crate::tools::wait_for_port(host, port, timeout_secs)
                    .await
                    .map(Some)
            }
            "sleep_ms" => {
                self.ensure_allowed(scope, tool_name)?;
                let ms = args.get("ms").and_then(|v| v.as_u64()).unwrap_or(500);
                crate::tools::sleep_ms(ms).await.map(Some)
            }
            _ => {
                if self.plugin_capability(tool_name).is_some() {
                    self.ensure_allowed(scope, tool_name)?;
                    let mut scoped_args_owned: Option<Value> = None;
                    if tool_name.starts_with("fi_")
                        && args
                            .get("agent_id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .unwrap_or("")
                            .is_empty()
                    {
                        if let Some(obj) = args.as_object() {
                            let mut cloned = obj.clone();
                            cloned.insert(
                                "agent_id".to_string(),
                                Value::String(scope.agent_id.clone()),
                            );
                            scoped_args_owned = Some(Value::Object(cloned));
                        }
                    }
                    let effective_args = scoped_args_owned.as_ref().unwrap_or(args);
                    if let Some(res) = self
                        .registry
                        .execute(tool_name, effective_args, &scope.workspace_root)
                        .await
                    {
                        return res.map(Some);
                    }
                }
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool_platform::{ToolProvider, ToolSpec};
    use serde_json::json;
    use tempfile::TempDir;

    struct MockWebBrowseProvider;

    #[async_trait::async_trait]
    impl ToolProvider for MockWebBrowseProvider {
        fn capability(&self) -> CapabilityTag {
            CapabilityTag::WebBrowse
        }

        fn specs(&self) -> Vec<ToolSpec> {
            vec![ToolSpec {
                name: "web_browse".to_string(),
                description: "Inspect a web page".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": { "url": { "type": "string" } },
                    "required": ["url"]
                }),
                capability: CapabilityTag::WebBrowse,
            }]
        }

        async fn execute(
            &self,
            tool_name: &str,
            args: &Value,
            _workspace: &Path,
        ) -> Result<ToolOutput> {
            Ok(ToolOutput {
                ok: true,
                value: json!({
                    "tool": tool_name,
                    "url": args.get("url").and_then(Value::as_str).unwrap_or(""),
                }),
            })
        }
    }

    #[tokio::test]
    async fn owned_paths_violation_is_blocked() {
        let tmp = TempDir::new().unwrap();
        let executor = UnifiedToolExecutor::new(Arc::new(CapabilityToolRegistry::new()));
        let scope = ExecutionScope::for_worker(
            tmp.path().to_path_buf(),
            "backend",
            vec!["src/api".to_string()],
            vec![],
            false,
        );

        assert!(scope.is_path_owned("src/api/routes.rs"));
        assert!(scope.is_path_owned("src/api"));
        assert!(!scope.is_path_owned("src/api_extra/routes.rs"));
        assert!(!scope.is_path_owned("src/api/../secret.rs"));
        assert!(!scope.is_path_owned("frontend/index.html"));

        let err = executor
            .execute(
                &scope,
                "write_file",
                &json!({ "path": "frontend/index.html", "content": "nope" }),
            )
            .await
            .expect_err("write outside owned_paths must fail");
        assert!(matches!(err, CoreError::PermissionDenied(_)));

        let traversal_err = executor
            .execute(
                &scope,
                "write_file",
                &json!({ "path": "src/api/../outside.rs", "content": "nope" }),
            )
            .await
            .expect_err("path traversal outside owned_paths must fail");
        assert!(matches!(traversal_err, CoreError::PermissionDenied(_)));

        let allowed = executor
            .execute(
                &scope,
                "write_file",
                &json!({ "path": "src/api/routes.rs", "content": "pub fn ok() {}" }),
            )
            .await
            .expect("write inside owned_paths should succeed")
            .expect("write_file should be handled");
        assert!(allowed.ok);
    }

    #[tokio::test]
    async fn role_capability_boundary_is_enforced() {
        let tmp = TempDir::new().unwrap();
        let executor = UnifiedToolExecutor::new(Arc::new(CapabilityToolRegistry::new()));
        let verify_scope =
            ExecutionScope::for_worker(tmp.path().to_path_buf(), "verify", vec![], vec![], false);

        assert!(executor.is_allowed(&verify_scope, "read_file"));
        assert!(!executor.is_allowed(&verify_scope, "write_file"));
        assert!(!executor.is_allowed(&verify_scope, "delete_file"));

        let err = executor
            .execute(
                &verify_scope,
                "write_file",
                &json!({ "path": "notes.txt", "content": "blocked" }),
            )
            .await
            .expect_err("verify role must not write files");
        assert!(matches!(err, CoreError::PermissionDenied(_)));

        let frontend_scope =
            ExecutionScope::for_worker(tmp.path().to_path_buf(), "frontend", vec![], vec![], false);
        assert!(!executor.is_allowed(&frontend_scope, "http_probe"));
        let http_err = executor
            .execute(
                &frontend_scope,
                "http_probe",
                &json!({ "url": "http://127.0.0.1:8080/health" }),
            )
            .await
            .expect_err("frontend role must not call http_probe by default");
        assert!(matches!(http_err, CoreError::PermissionDenied(_)));
    }

    #[tokio::test]
    async fn native_file_and_glob_tools_execute_through_unified_executor() {
        let tmp = TempDir::new().unwrap();
        let executor = UnifiedToolExecutor::new(Arc::new(CapabilityToolRegistry::new()));
        let scope = ExecutionScope::main_agent(tmp.path().to_path_buf(), false);

        let written = executor
            .execute(
                &scope,
                "write_file",
                &json!({ "path": "src/hello.txt", "content": "hello world\nsecond line\n" }),
            )
            .await
            .unwrap()
            .expect("write_file handled");
        assert!(written.ok);

        let read = executor
            .execute(&scope, "read_file", &json!({ "path": "src/hello.txt" }))
            .await
            .unwrap()
            .expect("read_file handled");
        assert!(read.ok);
        assert_eq!(read.value["content"], "hello world\nsecond line");

        let globbed = executor
            .execute(&scope, "glob_files", &json!({ "pattern": "**/*.txt" }))
            .await
            .unwrap()
            .expect("glob_files handled");
        assert!(globbed.ok);
        assert_eq!(globbed.value["total"], 1);
        assert_eq!(globbed.value["files"][0], "src/hello.txt");

        let deleted = executor
            .execute(&scope, "delete_file", &json!({ "path": "src/hello.txt" }))
            .await
            .unwrap()
            .expect("delete_file handled");
        assert!(deleted.ok);
        assert!(!tmp.path().join("src/hello.txt").exists());

        // Higher-level runtime tools return Ok(None)
        let runtime_tool = executor
            .execute(&scope, "create_plan", &json!({}))
            .await
            .unwrap();
        assert!(runtime_tool.is_none());
    }

    #[tokio::test]
    async fn plugin_tool_provider_executes_for_authorized_scopes_only() {
        let tmp = TempDir::new().unwrap();
        let mut registry = CapabilityToolRegistry::new();
        registry.register_provider(Arc::new(MockWebBrowseProvider));
        let executor = UnifiedToolExecutor::new(Arc::new(registry));

        let main_scope = ExecutionScope::main_agent(tmp.path().to_path_buf(), false);
        let main_out = executor
            .execute(
                &main_scope,
                "web_browse",
                &json!({ "url": "https://example.com" }),
            )
            .await
            .unwrap()
            .expect("main agent should dispatch web_browse plugin");
        assert!(main_out.ok);
        assert_eq!(main_out.value["url"], "https://example.com");

        let researcher_scope = ExecutionScope::for_worker(
            tmp.path().to_path_buf(),
            "researcher",
            vec![],
            vec![],
            false,
        );
        let researcher_out = executor
            .execute(
                &researcher_scope,
                "web_browse",
                &json!({ "url": "https://docs.rs" }),
            )
            .await
            .unwrap()
            .expect("researcher should dispatch web_browse plugin");
        assert!(researcher_out.ok);
        assert_eq!(researcher_out.value["url"], "https://docs.rs");

        let backend_scope =
            ExecutionScope::for_worker(tmp.path().to_path_buf(), "backend", vec![], vec![], false);
        let blocked = executor
            .execute(
                &backend_scope,
                "web_browse",
                &json!({ "url": "https://example.com" }),
            )
            .await
            .expect_err("backend without WebBrowse capability must be blocked");
        assert!(matches!(blocked, CoreError::PermissionDenied(_)));

        let backend_with_extra = ExecutionScope::for_worker(
            tmp.path().to_path_buf(),
            "backend",
            vec![],
            vec![CapabilityTag::WebBrowse],
            false,
        );
        let extra_out = executor
            .execute(
                &backend_with_extra,
                "web_browse",
                &json!({ "url": "https://rust-lang.org" }),
            )
            .await
            .unwrap()
            .expect("backend with WebBrowse extra capability should execute plugin");
        assert!(extra_out.ok);
        assert_eq!(extra_out.value["url"], "https://rust-lang.org");
    }
}
