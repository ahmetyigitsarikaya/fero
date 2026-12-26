//! Global project registry (`~/.fero/projects.json`) with atomic persistence.

use std::path::{Path, PathBuf};

use chrono::Utc;
use fero_protocol::{DaemonStateFile, PermissionProfile, ProjectRecord};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::{normalize_path_string, resolve_fero_home, workspace_hash};
use crate::error::{CoreError, Result};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ProjectsFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    projects: Vec<ProjectRecord>,
}

fn default_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectListEntry {
    #[serde(flatten)]
    pub record: ProjectRecord,
    pub exists: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectOpenInfo {
    pub record: ProjectRecord,
    pub daemon_state: Option<DaemonStateFile>,
}

/// Manages global registered projects under `<FERO_HOME or ~ >/.fero/projects.json`.
#[derive(Debug, Clone)]
pub struct ProjectRegistry {
    registry_path: PathBuf,
}

impl ProjectRegistry {
    pub fn default_registry() -> Result<Self> {
        let home = resolve_fero_home().ok_or_else(|| {
            CoreError::Config("cannot resolve home directory for projects.json".into())
        })?;
        Ok(Self {
            registry_path: home.join(".fero").join("projects.json"),
        })
    }

    pub fn with_path(registry_path: PathBuf) -> Self {
        Self { registry_path }
    }

    pub fn registry_path(&self) -> &Path {
        &self.registry_path
    }

    fn load_file(&self) -> Result<ProjectsFile> {
        if !self.registry_path.exists() {
            return Ok(ProjectsFile {
                version: 1,
                projects: Vec::new(),
            });
        }
        let raw = std::fs::read_to_string(&self.registry_path)?;
        let parsed: ProjectsFile = serde_json::from_str(&raw).map_err(|e| {
            CoreError::Config(format!("invalid {}: {e}", self.registry_path.display()))
        })?;
        Ok(parsed)
    }

    fn save_file(&self, data: &ProjectsFile) -> Result<()> {
        if let Some(parent) = self.registry_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(data)?;
        let tmp_path = self
            .registry_path
            .with_file_name(format!("projects.json.tmp.{}", std::process::id()));
        std::fs::write(&tmp_path, &bytes)?;
        #[cfg(windows)]
        {
            if self.registry_path.exists() {
                let _ = std::fs::remove_file(&self.registry_path);
            }
        }
        std::fs::rename(&tmp_path, &self.registry_path)?;
        Ok(())
    }

    /// Register or update a project directory in the global registry and non-destructively
    /// seed starter/global skills into `<project_root>/.fero/skills/`.
    pub fn register(
        &self,
        path: &Path,
        alias: Option<&str>,
        default_profile: Option<PermissionProfile>,
        notes: Option<String>,
    ) -> Result<ProjectRecord> {
        self.register_with_options(path, alias, default_profile, notes, true)
    }

    /// Register or update a project directory with explicit skill-seeding control.
    pub fn register_with_options(
        &self,
        path: &Path,
        alias: Option<&str>,
        default_profile: Option<PermissionProfile>,
        notes: Option<String>,
        seed_skills: bool,
    ) -> Result<ProjectRecord> {
        if !path.exists() || !path.is_dir() {
            return Err(CoreError::Config(format!(
                "project directory does not exist: {}",
                path.display()
            )));
        }
        if seed_skills {
            let _ = seed_project_skills(path);
        }
        let root_norm = normalize_path_string(path);
        let id = workspace_hash(path);
        let derived_name = alias
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .or_else(|| {
                Path::new(&root_norm)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(String::from)
            })
            .unwrap_or_else(|| id.clone());

        let mut file = self.load_file()?;
        let now = Utc::now();

        // Check if alias collides with a DIFFERENT root_path
        if file.projects.iter().any(|p| {
            p.name.eq_ignore_ascii_case(&derived_name)
                && !p.root_path.eq_ignore_ascii_case(&root_norm)
        }) {
            return Err(CoreError::Config(format!(
                "project alias '{}' is already registered to another directory",
                derived_name
            )));
        }

        if let Some(existing) = file
            .projects
            .iter_mut()
            .find(|p| p.root_path.eq_ignore_ascii_case(&root_norm) || p.id == id)
        {
            existing.name = derived_name;
            existing.root_path = root_norm;
            if let Some(prof) = default_profile {
                existing.default_profile = prof;
            }
            if let Some(n) = notes {
                existing.notes = Some(n);
            }
            existing.last_opened_at = now;
            let updated = existing.clone();
            self.save_file(&file)?;
            return Ok(updated);
        }

        let record = ProjectRecord {
            id,
            name: derived_name,
            root_path: root_norm,
            default_profile: default_profile.unwrap_or(PermissionProfile::Dev),
            last_session_id: None,
            notes,
            created_at: now,
            last_opened_at: now,
        };
        file.projects.push(record.clone());
        self.save_file(&file)?;
        Ok(record)
    }

    /// List all registered projects sorted by `last_opened_at` descending.
    pub fn list(&self) -> Result<Vec<ProjectListEntry>> {
        let mut file = self.load_file()?;
        file.projects
            .sort_by_key(|a| std::cmp::Reverse(a.last_opened_at));
        Ok(file
            .projects
            .into_iter()
            .map(|record| {
                let exists = Path::new(&record.root_path).is_dir();
                ProjectListEntry { record, exists }
            })
            .collect())
    }

    /// Find a registered project by case-insensitive name or id.
    pub fn find(&self, name_or_id: &str) -> Result<Option<ProjectRecord>> {
        let file = self.load_file()?;
        Ok(file
            .projects
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(name_or_id) || p.id == name_or_id))
    }

    /// Find a registered project by root path.
    pub fn find_by_root(&self, root_path: &Path) -> Result<Option<ProjectRecord>> {
        let norm = normalize_path_string(root_path);
        let file = self.load_file()?;
        Ok(file
            .projects
            .into_iter()
            .find(|p| p.root_path.eq_ignore_ascii_case(&norm)))
    }

    /// Remove a project from the registry without deleting any user files on disk.
    pub fn remove(&self, name_or_id: &str) -> Result<bool> {
        let mut file = self.load_file()?;
        let before = file.projects.len();
        file.projects
            .retain(|p| !p.name.eq_ignore_ascii_case(name_or_id) && p.id != name_or_id);
        let removed = file.projects.len() != before;
        if removed {
            self.save_file(&file)?;
        }
        Ok(removed)
    }

    /// Update `last_opened_at` and optionally `last_session_id` if this root is registered.
    pub fn touch_session(&self, root_path: &Path, session_id: Option<Uuid>) -> Result<()> {
        let norm = normalize_path_string(root_path);
        let mut file = self.load_file()?;
        if let Some(rec) = file
            .projects
            .iter_mut()
            .find(|p| p.root_path.eq_ignore_ascii_case(&norm))
        {
            rec.last_opened_at = Utc::now();
            if let Some(sid) = session_id {
                rec.last_session_id = Some(sid);
            }
            self.save_file(&file)?;
        }
        Ok(())
    }

    /// Prepare to open a registered project: validates directory exists, updates `last_opened_at`,
    /// and reads any active `daemon.json` for that project.
    pub fn open(&self, name_or_id: &str) -> Result<ProjectOpenInfo> {
        let mut file = self.load_file()?;
        let rec = file
            .projects
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(name_or_id) || p.id == name_or_id)
            .ok_or_else(|| CoreError::CapabilityNotFound(format!("project '{name_or_id}'")))?;

        if !Path::new(&rec.root_path).is_dir() {
            return Err(CoreError::Config(format!(
                "registered project directory is missing: {}",
                rec.root_path
            )));
        }
        rec.last_opened_at = Utc::now();
        let record = rec.clone();
        self.save_file(&file)?;

        let daemon_file = Path::new(&record.root_path)
            .join(".fero")
            .join("state")
            .join("daemon.json");
        let daemon_state = if daemon_file.exists() {
            std::fs::read(&daemon_file)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<DaemonStateFile>(&bytes).ok())
        } else {
            None
        };

        Ok(ProjectOpenInfo {
            record,
            daemon_state,
        })
    }
}

/// Copy a skill directory recursively, skipping build/VCS artifacts and never overwriting
/// an existing file in the destination.
fn copy_skill_dir_non_destructive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            ".git" | "__pycache__" | ".venv" | "node_modules" | "target"
        ) {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst.join(&name);
        if src_path.is_dir() {
            copy_skill_dir_non_destructive(&src_path, &dst_path)?;
        } else if src_path.is_file() && !dst_path.exists() {
            std::fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

/// Locate Fero's bundled `.agent/` directory (if running from the Fero repo or installed bundle).
fn discover_bundled_agent_dir() -> Option<PathBuf> {
    if std::env::var("FERO_DISABLE_BUNDLED_SEED")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return None;
    }
    if let Ok(explicit) = std::env::var("FERO_BUNDLED_AGENT_DIR") {
        let p = PathBuf::from(explicit.trim());
        if p.is_dir() {
            return Some(p);
        }
    }
    if cfg!(test) {
        return None;
    }
    // Walk up from current executable (e.g., target/debug/fero-gui.exe -> repo root/.agent)
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent().map(Path::to_path_buf);
        for _ in 0..5 {
            if let Some(dir) = cur {
                let candidate = dir.join(".agent");
                if candidate.is_dir()
                    && (candidate.join("skills").is_dir()
                        || candidate.join("skils").is_dir()
                        || candidate.join("tools").is_dir())
                {
                    return Some(candidate);
                }
                cur = dir.parent().map(Path::to_path_buf);
            } else {
                break;
            }
        }
    }
    None
}

/// Non-destructively seed available starter/global/bundled skills, tools, workflows, and
/// orchestrator guides into `<project_root>/.fero/`.
/// Source precedence:
/// 1. `<FERO_HOME or ~ >/.fero/`
/// 2. `<FERO_HOME or ~ >/.agent/`
/// 3. `FERO_TEMPLATE_SKILLS_DIR` env var (if set)
/// 4. Bundled Fero `.agent/` directory (auto-discovered relative to the Fero binary)
pub fn seed_project_skills(project_root: &Path) -> Result<usize> {
    let dest_fero = project_root.join(".fero");
    let dest_skills = dest_fero.join("skills");
    let dest_tools = dest_fero.join("tools");
    let dest_workflows = dest_fero.join("workflows");
    let dest_orch = dest_fero.join("orchestrator");
    std::fs::create_dir_all(&dest_skills)?;

    let mut skill_sources: Vec<PathBuf> = Vec::new();
    let mut tool_sources: Vec<PathBuf> = Vec::new();
    let mut workflow_sources: Vec<PathBuf> = Vec::new();
    let mut orch_sources: Vec<PathBuf> = Vec::new();

    if let Some(home) = resolve_fero_home() {
        for base in [home.join(".fero"), home.join(".agent")] {
            skill_sources.push(base.join("skills"));
            skill_sources.push(base.join("skils"));
            tool_sources.push(base.join("tools"));
            workflow_sources.push(base.join("workflows"));
            orch_sources.push(base.join("orchestrator"));
        }
    }
    if let Ok(tpl) = std::env::var("FERO_TEMPLATE_SKILLS_DIR") {
        let trimmed = tpl.trim();
        if !trimmed.is_empty() {
            skill_sources.push(PathBuf::from(trimmed));
        }
    }
    if let Some(bundled) = discover_bundled_agent_dir() {
        skill_sources.push(bundled.join("skills"));
        skill_sources.push(bundled.join("skils"));
        tool_sources.push(bundled.join("tools"));
        workflow_sources.push(bundled.join("workflows"));
        orch_sources.push(bundled.join("orchestrator"));
    }

    let mut seeded = 0usize;
    let canon_dest_skills = dest_skills
        .canonicalize()
        .unwrap_or_else(|_| dest_skills.clone());

    for src_root in skill_sources {
        if !src_root.is_dir() {
            continue;
        }
        let canon_src = src_root.canonicalize().unwrap_or_else(|_| src_root.clone());
        if canon_src == canon_dest_skills {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&src_root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() || !path.join("SKILL.md").is_file() {
                continue;
            }
            let Some(skill_name) = path.file_name() else {
                continue;
            };
            let target_dir = dest_skills.join(skill_name);
            if target_dir.exists() {
                continue;
            }
            if copy_skill_dir_non_destructive(&path, &target_dir).is_ok() {
                seeded += 1;
            }
        }
    }

    // Non-destructively seed Python tools, workflows, and orchestrator docs
    for (sources, dest) in [
        (tool_sources, dest_tools),
        (workflow_sources, dest_workflows),
        (orch_sources, dest_orch),
    ] {
        let canon_dest = dest.canonicalize().unwrap_or_else(|_| dest.clone());
        for src_root in sources {
            if !src_root.is_dir() {
                continue;
            }
            let canon_src = src_root.canonicalize().unwrap_or_else(|_| src_root.clone());
            if canon_src == canon_dest {
                continue;
            }
            if copy_skill_dir_non_destructive(&src_root, &dest).is_ok() {
                seeded += 1;
            }
        }
    }

    Ok(seeded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn register_seeds_skills_without_overwriting_existing() {
        let fake_home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();

        // Global skill in FERO_HOME/.agent/skills/frontend-craft
        let global_skill = fake_home
            .path()
            .join(".agent")
            .join("skills")
            .join("frontend-craft");
        std::fs::create_dir_all(global_skill.join("references")).unwrap();
        std::fs::write(global_skill.join("SKILL.md"), "# Global Frontend Craft\n").unwrap();
        std::fs::write(
            global_skill.join("references").join("tokens.md"),
            "tokens content",
        )
        .unwrap();

        // Pre-existing skill in project that MUST NOT be overwritten
        let existing_skill = proj
            .path()
            .join(".fero")
            .join("skills")
            .join("custom-skill");
        std::fs::create_dir_all(&existing_skill).unwrap();
        std::fs::write(
            existing_skill.join("SKILL.md"),
            "# Project Custom Version\n",
        )
        .unwrap();

        // Also create same-named skill in global to verify non-overwrite
        let global_dup = fake_home
            .path()
            .join(".fero")
            .join("skills")
            .join("custom-skill");
        std::fs::create_dir_all(&global_dup).unwrap();
        std::fs::write(global_dup.join("SKILL.md"), "# Global Overwrite Attempt\n").unwrap();

        let prev_home = std::env::var("FERO_HOME").ok();
        std::env::set_var("FERO_HOME", fake_home.path());

        let reg = ProjectRegistry::with_path(fake_home.path().join(".fero").join("projects.json"));
        reg.register(proj.path(), Some("seeded-app"), None, None)
            .unwrap();

        match prev_home {
            Some(v) => std::env::set_var("FERO_HOME", v),
            None => std::env::remove_var("FERO_HOME"),
        }

        // Verify global skill was seeded with references/
        assert_eq!(
            std::fs::read_to_string(
                proj.path()
                    .join(".fero")
                    .join("skills")
                    .join("frontend-craft")
                    .join("SKILL.md")
            )
            .unwrap(),
            "# Global Frontend Craft\n"
        );
        assert!(proj
            .path()
            .join(".fero")
            .join("skills")
            .join("frontend-craft")
            .join("references")
            .join("tokens.md")
            .is_file());

        // Verify pre-existing project skill was NOT overwritten
        assert_eq!(
            std::fs::read_to_string(existing_skill.join("SKILL.md")).unwrap(),
            "# Project Custom Version\n"
        );
    }
}
