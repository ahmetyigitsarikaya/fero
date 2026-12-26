//! Modular capability-based tool platform for role-filtered tool discovery and dispatch.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use fero_protocol::CapabilityTag;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::Result;
use crate::tools::ToolOutput;

/// Declarative specification of a tool exposed by a `ToolProvider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub capability: CapabilityTag,
}

/// Pluggable provider that exposes one or more tools under a declared `CapabilityTag`.
#[async_trait::async_trait]
pub trait ToolProvider: Send + Sync {
    fn capability(&self) -> CapabilityTag;
    fn specs(&self) -> Vec<ToolSpec>;
    async fn execute(&self, tool_name: &str, args: &Value, workspace: &Path) -> Result<ToolOutput>;
}

/// Set of capabilities permitted for a given agent role.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilityProfile {
    pub allowed_tags: HashSet<CapabilityTag>,
}

impl CapabilityProfile {
    /// Return the default capability set for a specialist role.
    pub fn for_role(role: &str) -> Self {
        let tags: &[CapabilityTag] = match role.trim().to_ascii_lowercase().as_str() {
            "backend" | "coder" => &[
                CapabilityTag::FsRead,
                CapabilityTag::FsWrite,
                CapabilityTag::CodeSearch,
                CapabilityTag::Shell,
                CapabilityTag::HttpProbe,
                CapabilityTag::Timing,
                CapabilityTag::SubAgentControl,
            ],
            "frontend" => &[
                CapabilityTag::FsRead,
                CapabilityTag::FsWrite,
                CapabilityTag::CodeSearch,
                CapabilityTag::Shell,
                CapabilityTag::Timing,
                CapabilityTag::SubAgentControl,
            ],
            "tester" => &[
                CapabilityTag::FsRead,
                CapabilityTag::FsWrite,
                CapabilityTag::CodeSearch,
                CapabilityTag::Shell,
                CapabilityTag::HttpProbe,
                CapabilityTag::Timing,
                CapabilityTag::SubAgentControl,
            ],
            "verify" | "reviewer" => &[
                CapabilityTag::FsRead,
                CapabilityTag::CodeSearch,
                CapabilityTag::Shell,
                CapabilityTag::HttpProbe,
                CapabilityTag::Timing,
                CapabilityTag::SubAgentControl,
            ],
            "researcher" => &[
                CapabilityTag::FsRead,
                CapabilityTag::CodeSearch,
                CapabilityTag::WebBrowse,
                CapabilityTag::Memory,
                CapabilityTag::SubAgentControl,
            ],
            "explorer" | "architect" => &[
                CapabilityTag::FsRead,
                CapabilityTag::CodeSearch,
                CapabilityTag::Memory,
                CapabilityTag::SubAgentControl,
            ],
            _ => &[
                CapabilityTag::FsRead,
                CapabilityTag::CodeSearch,
                CapabilityTag::SubAgentControl,
            ],
        };
        Self {
            allowed_tags: tags.iter().copied().collect(),
        }
    }

    /// Return whether `tag` is permitted by this profile.
    pub fn allows(&self, tag: CapabilityTag) -> bool {
        self.allowed_tags.contains(&tag)
    }

    /// Return a new profile combining this profile with `extra_caps`.
    pub fn with_extra_caps(&self, extra_caps: &[CapabilityTag]) -> Self {
        let mut allowed_tags = self.allowed_tags.clone();
        allowed_tags.extend(extra_caps.iter().copied());
        Self { allowed_tags }
    }
}

/// Map a built-in Fero tool name to its corresponding `CapabilityTag`.
pub fn builtin_tool_capability(tool_name: &str) -> CapabilityTag {
    match tool_name {
        "read_file" | "list_dir" => CapabilityTag::FsRead,
        "write_file" | "edit_file" | "append_file" | "replace_lines" | "delete_file" => {
            CapabilityTag::FsWrite
        }
        "grep_search" | "glob_files" | "ast_map" | "read_symbol" => CapabilityTag::CodeSearch,
        "run_shell" => CapabilityTag::Shell,
        name if name.starts_with("terminal_") => CapabilityTag::Shell,
        "http_probe" => CapabilityTag::HttpProbe,
        "wait_for_port" | "sleep_ms" => CapabilityTag::Timing,
        "create_plan" | "update_plan" | "update_task_checklist" => CapabilityTag::Planning,
        "finish_subtask"
        | "spawn_subagent"
        | "spawn_subagents"
        | "send_agent_message"
        | "read_agent_messages" => CapabilityTag::SubAgentControl,
        "remember_agent_note" => CapabilityTag::Memory,
        name if name.starts_with("blackboard_") => CapabilityTag::Memory,
        name if name.starts_with("fi_") => CapabilityTag::DesktopInteraction,
        "invoke_mcp_tool" => CapabilityTag::Mcp,
        _ => CapabilityTag::Mcp,
    }
}

/// Registry of pluggable `ToolProvider` instances filtered by role capability profiles.
#[derive(Default)]
pub struct CapabilityToolRegistry {
    providers: Vec<Arc<dyn ToolProvider>>,
}

impl CapabilityToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a new `ToolProvider`.
    pub fn register_provider(&mut self, provider: Arc<dyn ToolProvider>) {
        self.providers.push(provider);
    }

    /// Return all registered `ToolSpec`s allowed for `role` plus any `extra_caps`.
    pub fn specs_for_role(&self, role: &str, extra_caps: &[CapabilityTag]) -> Vec<ToolSpec> {
        let profile = CapabilityProfile::for_role(role).with_extra_caps(extra_caps);
        let mut specs = Vec::new();
        for provider in &self.providers {
            for spec in provider.specs() {
                if profile.allows(spec.capability) {
                    specs.push(spec);
                }
            }
        }
        specs
    }

    /// Check whether `tool_name` is permitted for `role` plus `extra_caps`.
    /// Checks registered providers first, then falls back to `builtin_tool_capability`.
    pub fn is_allowed_for_role(
        &self,
        role: &str,
        tool_name: &str,
        extra_caps: &[CapabilityTag],
    ) -> bool {
        let profile = CapabilityProfile::for_role(role).with_extra_caps(extra_caps);
        for provider in &self.providers {
            if let Some(spec) = provider.specs().into_iter().find(|s| s.name == tool_name) {
                return profile.allows(spec.capability);
            }
        }
        profile.allows(builtin_tool_capability(tool_name))
    }

    /// Dispatch `tool_name` to the registered provider that owns it, or return `None` if unhandled.
    pub async fn execute(
        &self,
        tool_name: &str,
        args: &Value,
        workspace: &Path,
    ) -> Option<Result<ToolOutput>> {
        for provider in &self.providers {
            let owns_tool = provider.specs().iter().any(|s| s.name == tool_name);
            if owns_tool {
                return Some(provider.execute(tool_name, args, workspace).await);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct MockWebBrowseProvider;

    #[async_trait::async_trait]
    impl ToolProvider for MockWebBrowseProvider {
        fn capability(&self) -> CapabilityTag {
            CapabilityTag::WebBrowse
        }

        fn specs(&self) -> Vec<ToolSpec> {
            vec![ToolSpec {
                name: "web_browse".to_string(),
                description: "Fetch and inspect a web page".to_string(),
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

    #[test]
    fn role_profiles_enforce_capability_boundaries() {
        let backend = CapabilityProfile::for_role("backend");
        assert!(backend.allows(CapabilityTag::FsRead));
        assert!(backend.allows(CapabilityTag::FsWrite));
        assert!(backend.allows(CapabilityTag::CodeSearch));
        assert!(backend.allows(CapabilityTag::Shell));
        assert!(backend.allows(CapabilityTag::HttpProbe));
        assert!(backend.allows(CapabilityTag::Timing));
        assert!(backend.allows(CapabilityTag::SubAgentControl));
        assert!(!backend.allows(CapabilityTag::WebBrowse));
        assert!(!backend.allows(CapabilityTag::Memory));

        let frontend = CapabilityProfile::for_role("frontend");
        assert!(frontend.allows(CapabilityTag::FsWrite));
        assert!(frontend.allows(CapabilityTag::Timing));
        assert!(!frontend.allows(CapabilityTag::HttpProbe));
        assert!(!frontend.allows(CapabilityTag::WebBrowse));

        let tester = CapabilityProfile::for_role("tester");
        assert!(tester.allows(CapabilityTag::FsWrite));
        assert!(tester.allows(CapabilityTag::HttpProbe));
        assert!(tester.allows(CapabilityTag::Timing));

        let verify = CapabilityProfile::for_role("verify");
        assert!(verify.allows(CapabilityTag::FsRead));
        assert!(verify.allows(CapabilityTag::HttpProbe));
        assert!(verify.allows(CapabilityTag::Shell));
        assert!(!verify.allows(CapabilityTag::FsWrite));

        let reviewer = CapabilityProfile::for_role("reviewer");
        assert_eq!(verify, reviewer);

        let researcher = CapabilityProfile::for_role("researcher");
        assert!(researcher.allows(CapabilityTag::WebBrowse));
        assert!(researcher.allows(CapabilityTag::Memory));
        assert!(!researcher.allows(CapabilityTag::FsWrite));
        assert!(!researcher.allows(CapabilityTag::Shell));

        let architect = CapabilityProfile::for_role("architect");
        assert!(architect.allows(CapabilityTag::FsRead));
        assert!(architect.allows(CapabilityTag::CodeSearch));
        assert!(architect.allows(CapabilityTag::Memory));
        assert!(!architect.allows(CapabilityTag::FsWrite));
        assert!(!architect.allows(CapabilityTag::WebBrowse));
    }

    #[test]
    fn builtin_tool_capability_maps_all_builtin_tools() {
        assert_eq!(builtin_tool_capability("read_file"), CapabilityTag::FsRead);
        assert_eq!(builtin_tool_capability("list_dir"), CapabilityTag::FsRead);
        assert_eq!(
            builtin_tool_capability("write_file"),
            CapabilityTag::FsWrite
        );
        assert_eq!(builtin_tool_capability("edit_file"), CapabilityTag::FsWrite);
        assert_eq!(
            builtin_tool_capability("append_file"),
            CapabilityTag::FsWrite
        );
        assert_eq!(
            builtin_tool_capability("replace_lines"),
            CapabilityTag::FsWrite
        );
        assert_eq!(
            builtin_tool_capability("delete_file"),
            CapabilityTag::FsWrite
        );
        assert_eq!(
            builtin_tool_capability("grep_search"),
            CapabilityTag::CodeSearch
        );
        assert_eq!(
            builtin_tool_capability("glob_files"),
            CapabilityTag::CodeSearch
        );
        assert_eq!(
            builtin_tool_capability("ast_map"),
            CapabilityTag::CodeSearch
        );
        assert_eq!(
            builtin_tool_capability("read_symbol"),
            CapabilityTag::CodeSearch
        );
        assert_eq!(builtin_tool_capability("run_shell"), CapabilityTag::Shell);
        assert_eq!(
            builtin_tool_capability("terminal_start"),
            CapabilityTag::Shell
        );
        assert_eq!(
            builtin_tool_capability("http_probe"),
            CapabilityTag::HttpProbe
        );
        assert_eq!(
            builtin_tool_capability("wait_for_port"),
            CapabilityTag::Timing
        );
        assert_eq!(builtin_tool_capability("sleep_ms"), CapabilityTag::Timing);
        assert_eq!(
            builtin_tool_capability("create_plan"),
            CapabilityTag::Planning
        );
        assert_eq!(
            builtin_tool_capability("update_plan"),
            CapabilityTag::Planning
        );
        assert_eq!(
            builtin_tool_capability("update_task_checklist"),
            CapabilityTag::Planning
        );
        assert_eq!(
            builtin_tool_capability("finish_subtask"),
            CapabilityTag::SubAgentControl
        );
        assert_eq!(
            builtin_tool_capability("spawn_subagent"),
            CapabilityTag::SubAgentControl
        );
        assert_eq!(
            builtin_tool_capability("spawn_subagents"),
            CapabilityTag::SubAgentControl
        );
        assert_eq!(
            builtin_tool_capability("send_agent_message"),
            CapabilityTag::SubAgentControl
        );
        assert_eq!(
            builtin_tool_capability("read_agent_messages"),
            CapabilityTag::SubAgentControl
        );
        assert_eq!(
            builtin_tool_capability("remember_agent_note"),
            CapabilityTag::Memory
        );
        assert_eq!(
            builtin_tool_capability("blackboard_write"),
            CapabilityTag::Memory
        );
        assert_eq!(
            builtin_tool_capability("invoke_mcp_tool"),
            CapabilityTag::Mcp
        );
    }

    #[tokio::test]
    async fn web_browse_provider_is_visible_to_researcher_and_extra_caps_only() {
        let mut registry = CapabilityToolRegistry::new();
        registry.register_provider(Arc::new(MockWebBrowseProvider));

        // Researcher gets WebBrowse automatically
        let researcher_specs = registry.specs_for_role("researcher", &[]);
        assert_eq!(researcher_specs.len(), 1);
        assert_eq!(researcher_specs[0].name, "web_browse");
        assert!(registry.is_allowed_for_role("researcher", "web_browse", &[]));

        // Backend does NOT get WebBrowse by default
        let backend_specs = registry.specs_for_role("backend", &[]);
        assert!(backend_specs.is_empty());
        assert!(!registry.is_allowed_for_role("backend", "web_browse", &[]));

        // Backend DOES get WebBrowse when explicitly granted in extra_caps
        let backend_extra_specs = registry.specs_for_role("backend", &[CapabilityTag::WebBrowse]);
        assert_eq!(backend_extra_specs.len(), 1);
        assert_eq!(backend_extra_specs[0].name, "web_browse");
        assert!(registry.is_allowed_for_role("backend", "web_browse", &[CapabilityTag::WebBrowse]));

        // Builtin fallback checks work alongside registered providers
        assert!(registry.is_allowed_for_role("backend", "http_probe", &[]));
        assert!(!registry.is_allowed_for_role("frontend", "http_probe", &[]));
        assert!(!registry.is_allowed_for_role("verify", "delete_file", &[]));

        // Execution dispatches to the registered provider
        let executed = registry
            .execute(
                "web_browse",
                &json!({ "url": "https://example.com" }),
                Path::new("."),
            )
            .await
            .expect("provider should handle web_browse")
            .expect("mock execution should succeed");
        assert!(executed.ok);
        assert_eq!(executed.value["url"], "https://example.com");

        // Unknown tool returns None
        assert!(registry
            .execute("unknown_tool", &json!({}), Path::new("."))
            .await
            .is_none());
    }
}
