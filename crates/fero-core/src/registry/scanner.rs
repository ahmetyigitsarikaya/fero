//! Dual `.fero/` and `.agent/` directory scanner with frontmatter/PEP 723 parsing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Context;
use fero_protocol::{CapabilityDescriptor, CapabilityKind, CapabilitySource};
use sha2::{Digest, Sha256};
use tokio::fs;
use walkdir::WalkDir;

use crate::error::Result;
use crate::sandbox::pep723::parse_pep723;

/// A capability discovered during scanning (before deduplication/precedence resolution).
#[derive(Debug, Clone)]
pub struct DiscoveredCapability {
    pub descriptor: CapabilityDescriptor,
    /// Full skill markdown content (for lazy loading).
    pub full_content: Option<String>,
    /// Sibling resource files (references/, scripts/, etc.).
    pub sibling_files: Vec<PathBuf>,
}

/// Scanner walks `.fero/` and `.agent/` directories and discovers capabilities.
pub struct CapabilityScanner {
    project_root: PathBuf,
}

impl CapabilityScanner {
    pub fn new(project_root: impl AsRef<Path>) -> Self {
        Self {
            project_root: project_root.as_ref().to_path_buf(),
        }
    }

    /// Scan both `.fero/` and `.agent/` directories.
    /// Returns discovered capabilities with source precedence already applied.
    pub async fn scan(&self) -> Result<Vec<DiscoveredCapability>> {
        let mut all_discovered = Vec::new();

        // Scan project .fero/ (highest precedence)
        let fero_dir = self.project_root.join(".fero");
        if fero_dir.exists() {
            let caps = self
                .scan_source(&fero_dir, CapabilitySource::ProjectFero)
                .await?;
            all_discovered.extend(caps);
        }

        // Scan project .agent/
        let agent_dir = self.project_root.join(".agent");
        if agent_dir.exists() {
            let caps = self
                .scan_source(&agent_dir, CapabilitySource::ProjectAgent)
                .await?;
            all_discovered.extend(caps);
        }

        // Scan global ~/.fero/ (respecting FERO_HOME)
        if let Some(home) = crate::config::resolve_fero_home() {
            let global_fero = home.join(".fero");
            if global_fero.exists() {
                let caps = self
                    .scan_source(&global_fero, CapabilitySource::GlobalFero)
                    .await?;
                all_discovered.extend(caps);
            }

            let global_agent = home.join(".agent");
            if global_agent.exists() {
                let caps = self
                    .scan_source(&global_agent, CapabilitySource::GlobalAgent)
                    .await?;
                all_discovered.extend(caps);
            }
        }

        // Resolve conflicts by precedence (keep highest precedence per capability id)
        let mut by_id: HashMap<String, DiscoveredCapability> = HashMap::new();
        for cap in all_discovered {
            let entry = by_id
                .entry(cap.descriptor.id.clone())
                .or_insert(cap.clone());
            // Keep the one with higher precedence (lower source enum value)
            if cap.descriptor.source.precedence() < entry.descriptor.source.precedence() {
                *entry = cap;
            }
        }

        Ok(by_id.into_values().collect())
    }

    /// Scan a single source directory (`.fero/` or `.agent/`).
    async fn scan_source(
        &self,
        root: &Path,
        source: CapabilitySource,
    ) -> Result<Vec<DiscoveredCapability>> {
        let mut caps = Vec::new();

        // skills/**/SKILL.md (and legacy/typo `skils/**/SKILL.md`)
        for sub in ["skills", "skils"] {
            let skills_dir = root.join(sub);
            if skills_dir.exists() {
                caps.extend(self.scan_skills(&skills_dir, source).await?);
            }
        }

        // orchestrator/*.md (high-level routing & protocol docs)
        let orch_dir = root.join("orchestrator");
        if orch_dir.exists() {
            caps.extend(self.scan_skills(&orch_dir, source).await?);
        }

        // workflows/*.md (slash-command workflows)
        let workflows_dir = root.join("workflows");
        if workflows_dir.exists() {
            caps.extend(self.scan_workflows(&workflows_dir, source).await?);
        }

        // tools/**/*.py
        let tools_dir = root.join("tools");
        if tools_dir.exists() {
            caps.extend(self.scan_tools(&tools_dir, source).await?);
        }

        // automations/*.toml
        let automations_dir = root.join("automations");
        if automations_dir.exists() {
            caps.extend(self.scan_automations(&automations_dir, source).await?);
        }

        // mcp.json
        let mcp_file = root.join("mcp.json");
        if mcp_file.exists() {
            caps.extend(self.scan_mcp(&mcp_file, source).await?);
        }

        Ok(caps)
    }

    /// Scan skill markdown files (only `SKILL.md` or direct children of `dir`; skips nested `references/*.md`).
    async fn scan_skills(
        &self,
        dir: &Path,
        source: CapabilitySource,
    ) -> Result<Vec<DiscoveredCapability>> {
        let mut caps = Vec::new();

        for entry in WalkDir::new(dir)
            .max_depth(3)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|s| s.to_str()) != Some("md") {
                continue;
            }
            let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            let is_direct_child = path.parent().map(|p| p == dir).unwrap_or(false);
            let is_skill_file = file_name.eq_ignore_ascii_case("skill.md") || is_direct_child;
            if !is_skill_file {
                continue;
            }

            let content = fs::read_to_string(path)
                .await
                .with_context(|| format!("read skill: {}", path.display()))?;

            let (frontmatter, body) = extract_frontmatter(&content);
            let name = frontmatter
                .get("name")
                .and_then(|v| v.as_str())
                .map(String::from)
                .unwrap_or_else(|| {
                    if file_name.eq_ignore_ascii_case("skill.md") {
                        path.parent()
                            .and_then(|p| p.file_name())
                            .and_then(|s| s.to_str())
                            .unwrap_or("unknown")
                            .to_string()
                    } else {
                        path.file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("unknown")
                            .to_string()
                    }
                });

            let summary = frontmatter
                .get("description")
                .or_else(|| frontmatter.get("summary"))
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| {
                    // Fallback: first paragraph of body
                    body.lines().find(|l| !l.trim().is_empty()).unwrap_or("")
                })
                .to_string();

            let tags = frontmatter
                .get("tags")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str())
                        .map(|s| s.to_string())
                        .collect()
                })
                .unwrap_or_default();

            let required_env = frontmatter
                .get("required_env")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str())
                        .map(|s| s.to_string())
                        .collect()
                })
                .unwrap_or_default();

            let entrypoint = match path.strip_prefix(&self.project_root) {
                Ok(relative) => relative.to_string_lossy().to_string(),
                Err(_) => path.to_string_lossy().to_string(),
            };
            let content_hash = hash_content(&content);

            let id = CapabilityDescriptor::canonical_id(CapabilityKind::Skill, &name);
            let descriptor = CapabilityDescriptor {
                id: id.clone(),
                name: name.clone(),
                kind: CapabilityKind::Skill,
                source,
                summary,
                tags,
                entrypoint_path: entrypoint,
                input_schema: None,
                required_env,
                content_hash,
            };

            // Collect sibling files in the same directory
            let mut siblings = Vec::new();
            if let Some(parent) = path.parent() {
                let mut entries = fs::read_dir(parent).await?;
                while let Some(e) = entries.next_entry().await? {
                    let p = e.path();
                    if p != path && p.is_file() {
                        siblings.push(
                            p.strip_prefix(&self.project_root)
                                .unwrap_or(&p)
                                .to_path_buf(),
                        );
                    }
                }
            }

            caps.push(DiscoveredCapability {
                descriptor,
                full_content: Some(content),
                sibling_files: siblings,
            });
        }

        Ok(caps)
    }

    /// Scan workflow markdown files (`workflows/*.md`) as `SlashCommand` capabilities.
    async fn scan_workflows(
        &self,
        dir: &Path,
        source: CapabilitySource,
    ) -> Result<Vec<DiscoveredCapability>> {
        let mut caps = Vec::new();
        for entry in WalkDir::new(dir)
            .max_depth(2)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|s| s.to_str()) != Some("md") {
                continue;
            }
            let content = fs::read_to_string(path)
                .await
                .with_context(|| format!("read workflow: {}", path.display()))?;
            let (frontmatter, body) = extract_frontmatter(&content);
            let name = frontmatter
                .get("name")
                .and_then(|v| v.as_str())
                .map(String::from)
                .unwrap_or_else(|| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("workflow")
                        .to_string()
                });
            let summary = frontmatter
                .get("description")
                .or_else(|| frontmatter.get("summary"))
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| body.lines().find(|l| !l.trim().is_empty()).unwrap_or(""))
                .to_string();
            let entrypoint = match path.strip_prefix(&self.project_root) {
                Ok(relative) => relative.to_string_lossy().to_string(),
                Err(_) => path.to_string_lossy().to_string(),
            };
            let id = CapabilityDescriptor::canonical_id(CapabilityKind::SlashCommand, &name);
            caps.push(DiscoveredCapability {
                descriptor: CapabilityDescriptor {
                    id,
                    name,
                    kind: CapabilityKind::SlashCommand,
                    source,
                    summary,
                    tags: vec!["workflow".into()],
                    entrypoint_path: entrypoint,
                    input_schema: None,
                    required_env: vec![],
                    content_hash: hash_content(&content),
                },
                full_content: Some(content),
                sibling_files: vec![],
            });
        }
        Ok(caps)
    }

    /// Scan Python tools with PEP 723 metadata or standard CLI docstrings.
    async fn scan_tools(
        &self,
        dir: &Path,
        source: CapabilitySource,
    ) -> Result<Vec<DiscoveredCapability>> {
        let mut caps = Vec::new();

        for entry in WalkDir::new(dir).into_iter().filter_map(|e| e.ok()) {
            let path = entry.path();

            // Ignore virtual environments, caches, build dirs and helper modules.
            if path.components().any(|component| {
                matches!(
                    component.as_os_str().to_string_lossy().as_ref(),
                    ".venv"
                        | "venv"
                        | "__pycache__"
                        | "node_modules"
                        | ".git"
                        | "target"
                        | "site-packages"
                )
            }) {
                continue;
            }

            if path.extension().and_then(|s| s.to_str()) != Some("py") {
                continue;
            }

            let file_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            if file_name == "__init__.py"
                || file_name.starts_with('_')
                || file_name.starts_with("test_")
            {
                continue;
            }

            // Parse PEP 723
            let meta = parse_pep723(path)?;

            let content = fs::read_to_string(path)
                .await
                .with_context(|| format!("read tool: {}", path.display()))?;

            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_string();
            let summary = meta.fero_summary.unwrap_or_else(|| {
                // Prefer module docstring first line, then first comment line
                extract_python_docstring_summary(&content).unwrap_or_else(|| {
                    content
                        .lines()
                        .find(|l| {
                            let t = l.trim_start();
                            t.starts_with('#') && !t.starts_with("#!") && !t.contains("script")
                        })
                        .map(|l| l.trim_start_matches('#').trim().to_string())
                        .unwrap_or_else(|| format!("Python tool: {}", name))
                })
            });

            let required_env = meta.fero_env;

            let entrypoint = match path.strip_prefix(&self.project_root) {
                Ok(relative) => relative.to_string_lossy().to_string(),
                Err(_) => path.to_string_lossy().to_string(),
            };
            let content_hash = hash_content(&content);

            let id = CapabilityDescriptor::canonical_id(CapabilityKind::PythonTool, &name);
            let descriptor = CapabilityDescriptor {
                id: id.clone(),
                name: name.clone(),
                kind: CapabilityKind::PythonTool,
                source,
                summary,
                tags: vec!["python".into(), "tool".into()],
                entrypoint_path: entrypoint,
                input_schema: None, // Could be extracted from function signatures
                required_env,
                content_hash,
            };

            caps.push(DiscoveredCapability {
                descriptor,
                full_content: Some(content),
                sibling_files: vec![],
            });
        }

        Ok(caps)
    }

    /// Scan automation TOML files.
    async fn scan_automations(
        &self,
        dir: &Path,
        source: CapabilitySource,
    ) -> Result<Vec<DiscoveredCapability>> {
        let mut caps = Vec::new();

        let mut entries = fs::read_dir(dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("toml") {
                continue;
            }

            let content = fs::read_to_string(&path)
                .await
                .with_context(|| format!("read automation: {}", path.display()))?;

            // Parse TOML to get name
            let parsed: toml::Value = toml::from_str(&content)?;
            let name = parsed
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("unknown")
                })
                .to_string();

            let summary = parsed
                .get("prompt")
                .or_else(|| parsed.get("description"))
                .and_then(|v| v.as_str())
                .unwrap_or("Automation rule")
                .to_string();

            let entrypoint = match path.strip_prefix(&self.project_root) {
                Ok(relative) => relative.to_string_lossy().to_string(),
                Err(_) => path.to_string_lossy().to_string(),
            };
            let content_hash = hash_content(&content);

            let id = CapabilityDescriptor::canonical_id(CapabilityKind::Automation, &name);
            let descriptor = CapabilityDescriptor {
                id: id.clone(),
                name: name.clone(),
                kind: CapabilityKind::Automation,
                source,
                summary,
                tags: vec!["automation".into()],
                entrypoint_path: entrypoint,
                input_schema: None,
                required_env: vec![],
                content_hash,
            };

            caps.push(DiscoveredCapability {
                descriptor,
                full_content: Some(content),
                sibling_files: vec![],
            });
        }

        Ok(caps)
    }

    /// Scan MCP configuration (mcp.json).
    async fn scan_mcp(
        &self,
        path: &Path,
        source: CapabilitySource,
    ) -> Result<Vec<DiscoveredCapability>> {
        let content = fs::read_to_string(path)
            .await
            .with_context(|| format!("read mcp.json: {}", path.display()))?;

        let parsed: serde_json::Value = serde_json::from_str(&content)?;
        let mut caps = Vec::new();

        // Support both { "mcpServers": { ... } } and direct { "serverName": { ... } }
        let servers = parsed.get("mcpServers").unwrap_or(&parsed);

        if let Some(obj) = servers.as_object() {
            for (name, config) in obj {
                let summary = config
                    .get("description")
                    .or_else(|| config.get("summary"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("MCP server")
                    .to_string();

                let required_env = config
                    .get("env")
                    .and_then(|v| v.as_object())
                    .map(|obj| obj.keys().cloned().collect())
                    .unwrap_or_default();

                let entrypoint = path
                    .strip_prefix(&self.project_root)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .to_string();
                let content_hash = hash_content(&content);

                let id = CapabilityDescriptor::canonical_id(CapabilityKind::McpTool, name);
                let descriptor = CapabilityDescriptor {
                    id: id.clone(),
                    name: name.clone(),
                    kind: CapabilityKind::McpTool,
                    source,
                    summary,
                    tags: vec!["mcp".into()],
                    entrypoint_path: entrypoint,
                    input_schema: None,
                    required_env,
                    content_hash,
                };

                caps.push(DiscoveredCapability {
                    descriptor,
                    full_content: Some(content.clone()),
                    sibling_files: vec![],
                });
            }
        }

        Ok(caps)
    }
}

/// Extract the first non-empty line of a top-level Python triple-quoted module docstring.
fn extract_python_docstring_summary(content: &str) -> Option<String> {
    let mut rest = content.trim_start();
    if rest.starts_with("#!") {
        rest = rest.split_once('\n')?.1.trim_start();
    }
    for delim in ["\"\"\"", "'''"] {
        if let Some(after) = rest.strip_prefix(delim) {
            if let Some((body, _)) = after.split_once(delim) {
                for line in body.lines() {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
        }
    }
    None
}

/// Extract YAML frontmatter from markdown content.
/// Returns (frontmatter_map, body_without_frontmatter).
fn extract_frontmatter(content: &str) -> (serde_json::Map<String, serde_json::Value>, String) {
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() < 3 || lines[0].trim() != "---" {
        return (serde_json::Map::new(), content.to_string());
    }

    let mut end_idx = None;
    for (i, line) in lines.iter().enumerate().skip(1) {
        if line.trim() == "---" {
            end_idx = Some(i);
            break;
        }
    }

    if let Some(end) = end_idx {
        let fm_content = lines[1..end].join("\n");
        if let Ok(fm) = serde_yaml::from_str::<serde_json::Value>(&fm_content) {
            if let Some(map) = fm.as_object() {
                let body = lines[end + 1..].join("\n");
                return (map.clone(), body);
            }
        }
    }

    (serde_json::Map::new(), content.to_string())
}

/// SHA-256 hash of content for incremental indexing.
fn hash_content(content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::write;
    use tempfile::TempDir;

    #[tokio::test]
    async fn scans_skill_with_frontmatter() {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".fero").join("skills").join("test")).unwrap();
        write(
            tmp.path()
                .join(".fero")
                .join("skills")
                .join("test")
                .join("SKILL.md"),
            r#"---
name: test-skill
description: A test skill
tags: [test, example]
---
# Test Skill

This is the body."#,
        )
        .unwrap();

        let scanner = CapabilityScanner::new(tmp.path());
        let caps: Vec<_> = scanner
            .scan()
            .await
            .unwrap()
            .into_iter()
            .filter(|c| c.descriptor.source == CapabilitySource::ProjectFero)
            .collect();

        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].descriptor.name, "test-skill");
        assert_eq!(caps[0].descriptor.kind, CapabilityKind::Skill);
        assert_eq!(caps[0].descriptor.source, CapabilitySource::ProjectFero);
        assert!(caps[0].full_content.is_some());
    }

    #[tokio::test]
    async fn scans_python_tool_with_pep723() {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".fero").join("tools")).unwrap();
        write(
            tmp.path().join(".fero").join("tools").join("echo.py"),
            r#"# /// script
# requires-python = ">=3.10"
# dependencies = ["requests"]
# ///
# fero:summary Echo tool for testing
# fero:env API_KEY
import sys, json
print("hello")"#,
        )
        .unwrap();

        let scanner = CapabilityScanner::new(tmp.path());
        let caps: Vec<_> = scanner
            .scan()
            .await
            .unwrap()
            .into_iter()
            .filter(|c| c.descriptor.source == CapabilitySource::ProjectFero)
            .collect();

        assert_eq!(caps.len(), 1);
        assert_eq!(caps[0].descriptor.name, "echo");
        assert_eq!(caps[0].descriptor.kind, CapabilityKind::PythonTool);
        assert_eq!(caps[0].descriptor.required_env, vec!["API_KEY"]);
    }

    #[tokio::test]
    async fn precedence_project_fero_over_agent() {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join(".fero").join("skills").join("duplicate")).unwrap();
        std::fs::create_dir_all(tmp.path().join(".agent").join("skills").join("duplicate"))
            .unwrap();
        // Same skill name in both .fero/ and .agent/
        write(
            tmp.path()
                .join(".fero")
                .join("skills")
                .join("duplicate")
                .join("SKILL.md"),
            r#"---
name: duplicate
description: from .fero
---
"#,
        )
        .unwrap();
        write(
            tmp.path()
                .join(".agent")
                .join("skills")
                .join("duplicate")
                .join("SKILL.md"),
            r#"---
name: duplicate
description: from .agent
---
"#,
        )
        .unwrap();

        let scanner = CapabilityScanner::new(tmp.path());
        let caps = scanner.scan().await.unwrap();

        // Should only have one, from .fero/ (higher precedence)
        let dup = caps
            .iter()
            .find(|c| c.descriptor.name == "duplicate")
            .unwrap();
        assert_eq!(dup.descriptor.source, CapabilitySource::ProjectFero);
        assert_eq!(dup.descriptor.summary, "from .fero");
    }
}
