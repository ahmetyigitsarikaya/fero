//! Zero-config project detector and dual `.fero/` + `.agent/` path resolver.

use std::path::{Path, PathBuf};

use fero_protocol::{ProjectMetadata, WorkspaceConfig};
use sha2::Digest;

/// Well-known project root markers (highest to lowest priority).
const ROOT_MARKERS: &[&str] = &[
    ".fero",
    ".agent",
    ".git",
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
];

/// Locate the project root by walking up from `cwd`, or use an explicit `start_dir` directly
/// when provided (preventing an empty newly-created project folder from walking up into a parent repo).
pub async fn find_project_root(start_dir: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    if let Some(explicit) = start_dir {
        return Ok(explicit.canonicalize().unwrap_or(explicit));
    }

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let cwd_canonical = cwd.canonicalize().unwrap_or_else(|_| cwd.clone());
    let home_canonical = resolve_fero_home().map(|h| h.canonicalize().unwrap_or(h));
    let os_home_canonical = dirs_next::home_dir().map(|h| h.canonicalize().unwrap_or(h));
    let mut current = cwd_canonical;

    loop {
        let is_home = home_canonical.as_ref() == Some(&current)
            || os_home_canonical.as_ref() == Some(&current);
        for marker in ROOT_MARKERS {
            // ~/.fero and ~/.agent are global capability roots, not a project root marker
            if is_home && matches!(*marker, ".fero" | ".agent") {
                continue;
            }
            if current.join(marker).exists() {
                return Ok(current);
            }
        }
        if !current.pop() {
            // Reached filesystem root without finding markers
            return Ok(cwd);
        }
    }
}

/// Resolve all Fero directories relative to the project root.
/// Creates `<root>/.fero/state/` lazily (only when the daemon actually runs).
pub fn resolve_project_dirs(root: &Path) -> ProjectDirs {
    let clean_root = crate::tools::strip_windows_verbatim_prefix(root);
    let fero_dir = clean_root.join(".fero");
    let agent_dir = clean_root.join(".agent");
    let state_dir = fero_dir.join("state");

    ProjectDirs {
        root: clean_root,
        fero_dir: fero_dir.clone(),
        agent_dir,
        state_dir: state_dir.clone(),
        db_path: state_dir.join("fero.db"),
        daemon_file: state_dir.join("daemon.json"),
        agent_md_path: fero_dir.join("AGENT.md"),
    }
}

/// All computed directory paths for a project.
#[derive(Debug, Clone)]
pub struct ProjectDirs {
    pub root: PathBuf,
    pub fero_dir: PathBuf,
    pub agent_dir: PathBuf,
    pub state_dir: PathBuf,
    pub db_path: PathBuf,
    pub daemon_file: PathBuf,
    pub agent_md_path: PathBuf,
}

/// Build the `ProjectMetadata` struct from `ProjectDirs`.
pub fn build_metadata(dirs: &ProjectDirs) -> ProjectMetadata {
    let name = dirs
        .root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string();

    let markers = ROOT_MARKERS
        .iter()
        .filter(|m| dirs.root.join(m).exists())
        .map(|m| m.to_string())
        .collect();

    ProjectMetadata {
        name,
        root: dirs.root.to_string_lossy().to_string(),
        markers,
        fero_dir: dirs.fero_dir.to_string_lossy().to_string(),
        agent_dir: dirs.agent_dir.to_string_lossy().to_string(),
        state_dir: dirs.state_dir.to_string_lossy().to_string(),
        db_path: dirs.db_path.to_string_lossy().to_string(),
        daemon_file: dirs.daemon_file.to_string_lossy().to_string(),
        agent_md_path: dirs.agent_md_path.to_string_lossy().to_string(),
    }
}

/// Resolve Fero's global home directory (`FERO_HOME` env var > `dirs_next::home_dir()`).
pub fn resolve_fero_home() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("FERO_HOME") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    dirs_next::home_dir()
}

/// Normalize a path cleanly (canonicalize if possible, strip Windows `\\?\`, use forward slashes).
pub fn normalize_path_string(path: &Path) -> String {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let raw = canonical.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped.replace('\\', "/")
}

/// Deterministic short workspace hash for local IPC endpoints.
/// Canonicalizes the project root and uses the first 12 lowercase hex digits of SHA-256.
pub fn workspace_hash(project_root: &Path) -> String {
    let root = normalize_path_string(project_root);
    let mut hasher = sha2::Sha256::new();
    sha2::Digest::update(&mut hasher, root.as_bytes());
    let digest = sha2::Digest::finalize(hasher);
    format!("{:x}", digest).chars().take(12).collect()
}

/// Locate the `uv` binary on the host (Windows: `uv.exe`, Unix: `uv`).
/// Checks `UV_BIN` env var, then `PATH`, then common install locations.
pub fn find_uv_binary() -> Option<PathBuf> {
    // 1. Explicit override
    if let Ok(explicit) = std::env::var("UV_BIN") {
        let p = PathBuf::from(explicit);
        if p.exists() {
            return Some(p);
        }
    }

    // 2. PATH lookup
    if let Ok(path) = which::which("uv") {
        return Some(path);
    }
    #[cfg(windows)]
    if let Ok(path) = which::which("uv.exe") {
        return Some(path);
    }

    // 3. Common Windows user install locations
    #[cfg(windows)]
    {
        let candidates = vec![
            std::env::var("APPDATA").ok().map(|p| {
                PathBuf::from(p)
                    .join("Python")
                    .join("Scripts")
                    .join("uv.exe")
            }),
            std::env::var("LOCALAPPDATA").ok().map(|p| {
                PathBuf::from(p)
                    .join("Python")
                    .join("Scripts")
                    .join("uv.exe")
            }),
            std::env::var("USERPROFILE")
                .ok()
                .map(|p| PathBuf::from(p).join(".local").join("bin").join("uv.exe")),
            std::env::var("USERPROFILE").ok().map(|p| {
                PathBuf::from(p)
                    .join("AppData")
                    .join("Roaming")
                    .join("Python")
                    .join("Python311")
                    .join("Scripts")
                    .join("uv.exe")
            }),
            std::env::var("USERPROFILE")
                .ok()
                .map(|p| PathBuf::from(p).join(".cargo").join("bin").join("uv.exe")),
        ];
        for c in candidates.into_iter().flatten() {
            if c.exists() {
                return Some(c);
            }
        }
    }

    // 4. Common Unix locations
    #[cfg(unix)]
    {
        let candidates = vec![
            Some(PathBuf::from("/usr/local/bin/uv")),
            Some(PathBuf::from("/opt/homebrew/bin/uv")),
            dirs_next::home_dir().map(|h| h.join(".local/bin/uv")),
            dirs_next::home_dir().map(|h| h.join(".cargo/bin/uv")),
        ];
        for c in candidates.into_iter().flatten() {
            if c.exists() {
                return Some(c);
            }
        }
    }

    None
}

/// Load `RuntimeConfig` with global-first models (`~/.fero/config.toml`) so configured providers
/// and active model selections apply across every workspace automatically.
/// Project `.fero/config.toml` can still supply non-model overrides or extra providers without
/// wiping out the user's global model catalog.
pub fn load_runtime_config(
    project_root: &std::path::Path,
) -> anyhow::Result<fero_protocol::RuntimeConfig> {
    let mut runtime = fero_protocol::RuntimeConfig::default();
    let mut has_global = false;

    if let Some(home) = resolve_fero_home() {
        let global = home.join(".fero").join("config.toml");
        if global.exists() {
            let text = std::fs::read_to_string(&global)?;
            runtime = toml::from_str(&text)?;
            has_global = true;
        }
    }

    let project = project_root.join(".fero").join("config.toml");
    if project.exists() {
        let text = std::fs::read_to_string(&project)?;
        let proj_cfg: fero_protocol::RuntimeConfig = toml::from_str(&text)?;
        if !has_global {
            runtime = proj_cfg;
        } else {
            // Keep global providers & active_provider as the source of truth;
            // merge any additional project-only providers without overwriting global ones,
            // while allowing project-level runtime tuning (profile, turns, compaction).
            for (k, v) in proj_cfg.providers {
                runtime.providers.entry(k).or_insert(v);
            }
            if runtime.active_provider.is_none() {
                runtime.active_provider = proj_cfg.active_provider;
            }
            if runtime.continuation_prompt.is_none() {
                runtime.continuation_prompt = proj_cfg.continuation_prompt;
            }
            runtime.default_profile = proj_cfg.default_profile;
            runtime.max_agent_turns = proj_cfg.max_agent_turns;
            runtime.max_auto_continues = proj_cfg.max_auto_continues;
            runtime.max_context_tokens = proj_cfg.max_context_tokens;
            runtime.compaction_threshold_ratio = proj_cfg.compaction_threshold_ratio;
            runtime.max_parallel_agents = proj_cfg.max_parallel_agents;
            runtime.auto_seed_skills_on_project_add = proj_cfg.auto_seed_skills_on_project_add;
            runtime.stream_enabled = proj_cfg.stream_enabled;
            runtime.request_timeout_sec = proj_cfg.request_timeout_sec;
            runtime.shell_default_timeout_ms = proj_cfg.shell_default_timeout_ms;
            runtime.shell_max_timeout_ms = proj_cfg.shell_max_timeout_ms;
            runtime.automations_enabled = proj_cfg.automations_enabled;
            runtime.default_cooldown_sec = proj_cfg.default_cooldown_sec;
            runtime.default_daily_token_budget = proj_cfg.default_daily_token_budget;
            runtime.log_level = proj_cfg.log_level;
            runtime.max_log_file_mb = proj_cfg.max_log_file_mb;
            runtime.retain_days = proj_cfg.retain_days;
        }
    }

    if let Ok(provider) = std::env::var("FERO_PROVIDER") {
        runtime.active_provider = Some(provider);
    }
    if let Ok(model) = std::env::var("FERO_MODEL") {
        if let Some(provider) = runtime.active_provider.as_ref() {
            if let Some(entry) = runtime.providers.get_mut(provider) {
                entry.model = model;
            }
        }
    }
    if let Ok(base_url) = std::env::var("FERO_BASE_URL") {
        if let Some(provider) = runtime.active_provider.as_ref() {
            if let Some(entry) = runtime.providers.get_mut(provider) {
                entry.base_url = base_url;
            }
        }
    }

    Ok(runtime)
}

/// Atomically write UTF-8 text to `path` using a unique temp file in the same directory.
pub fn atomic_write_string(path: &Path, content: &str) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let unique = uuid::Uuid::new_v4();
    let tmp_path = path.with_file_name(format!(".{file_name}.{unique}.tmp"));
    std::fs::write(&tmp_path, content)?;
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        // Windows rename onto an existing file can fail with AlreadyExists / AccessDenied;
        // try copying in-place only if rename failed, then remove the temp file cleanly.
        if path.exists() {
            std::fs::copy(&tmp_path, path)?;
            let _ = std::fs::remove_file(&tmp_path);
        } else {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err.into());
        }
    }
    Ok(())
}

/// Load `RuntimeConfig` for a specific persistence scope (`"project"` -> `<root>/.fero/config.toml`,
/// `"global"` -> `~/.fero/config.toml`).
pub fn load_scoped_runtime_config(
    project_root: &Path,
    scope: &str,
) -> anyhow::Result<(PathBuf, fero_protocol::RuntimeConfig)> {
    if scope.eq_ignore_ascii_case("project") {
        let fero_dir = project_root.join(".fero");
        std::fs::create_dir_all(&fero_dir)?;
        let path = fero_dir.join("config.toml");
        let runtime = if path.exists() {
            let text = std::fs::read_to_string(&path)?;
            toml::from_str::<fero_protocol::RuntimeConfig>(&text).unwrap_or_default()
        } else {
            load_runtime_config(project_root).unwrap_or_default()
        };
        Ok((path, runtime))
    } else {
        load_global_runtime_config()
    }
}

/// Atomically persist `RuntimeConfig` to either `"project"` (`<root>/.fero/config.toml`)
/// or `"global"` (`~/.fero/config.toml`).
pub fn save_scoped_runtime_config(
    project_root: &Path,
    scope: &str,
    runtime: &fero_protocol::RuntimeConfig,
) -> anyhow::Result<PathBuf> {
    let path = if scope.eq_ignore_ascii_case("project") {
        let fero_dir = project_root.join(".fero");
        std::fs::create_dir_all(&fero_dir)?;
        fero_dir.join("config.toml")
    } else {
        let home = resolve_fero_home()
            .ok_or_else(|| anyhow::anyhow!("unable to resolve home directory for global config"))?;
        let fero_dir = home.join(".fero");
        std::fs::create_dir_all(&fero_dir)?;
        fero_dir.join("config.toml")
    };
    let serialized = toml::to_string_pretty(runtime)?;
    atomic_write_string(&path, &serialized)?;
    Ok(path)
}

/// Load global `~/.fero/config.toml` (or default if absent).
pub fn load_global_runtime_config() -> anyhow::Result<(PathBuf, fero_protocol::RuntimeConfig)> {
    let home = resolve_fero_home()
        .ok_or_else(|| anyhow::anyhow!("unable to resolve home directory for global config"))?;
    let fero_dir = home.join(".fero");
    std::fs::create_dir_all(&fero_dir)?;
    let global_path = fero_dir.join("config.toml");
    let runtime = if global_path.exists() {
        let text = std::fs::read_to_string(&global_path)?;
        toml::from_str::<fero_protocol::RuntimeConfig>(&text).unwrap_or_default()
    } else {
        fero_protocol::RuntimeConfig::default()
    };
    Ok((global_path, runtime))
}

/// Persist the user's selected provider & model globally into `~/.fero/config.toml`
/// (respecting `FERO_HOME`) via atomic write-rename so every project inherits the choice.
pub fn persist_global_model_selection(provider: &str, model: &str) -> anyhow::Result<PathBuf> {
    let (global_path, mut runtime) = load_global_runtime_config()?;

    runtime.active_provider = Some(provider.to_string());
    if let Some(entry) = runtime.providers.get_mut(provider) {
        entry.model = model.to_string();
        if let Some(found) = entry.models.iter_mut().find(|m| m.id == model) {
            found.enabled = true;
            if let Some(ctx) = found.context_window {
                entry.context_window = Some(ctx);
            }
            if let Some(st) = found.supports_thinking {
                entry.supports_thinking = Some(st);
            }
        } else {
            let kind = fero_protocol::ProviderKind::parse(&entry.kind)
                .unwrap_or(fero_protocol::ProviderKind::OpenAiCompat);
            let meta = crate::llm::infer_model_metadata(kind, entry.preset.as_deref(), model);
            entry.context_window = Some(meta.context_window);
            entry.supports_thinking = Some(meta.supports_thinking);
            entry.models.push(fero_protocol::ProviderModelEntry {
                id: model.to_string(),
                display_name: None,
                enabled: true,
                context_window: Some(meta.context_window),
                max_output_tokens: Some(meta.max_output_tokens),
                supports_tools: Some(meta.supports_tools),
                supports_thinking: Some(meta.supports_thinking),
                supported_think_levels: meta.supported_think_levels,
            });
        }
    } else if provider == "mock" {
        runtime.providers.insert(
            "mock".to_string(),
            fero_protocol::RuntimeProviderConfig {
                kind: "mock".to_string(),
                base_url: String::new(),
                model: model.to_string(),
                models: Vec::new(),
                api_key_env: None,
                fallback: None,
                preset: Some("mock".into()),
                context_window: Some(32_768),
                supports_tools: Some(true),
                supports_thinking: Some(false),
                extra_headers: std::collections::HashMap::new(),
            },
        );
    }

    let serialized = toml::to_string_pretty(&runtime)?;
    atomic_write_string(&global_path, &serialized)?;
    Ok(global_path)
}

/// Persist updated multi-model list for a provider in `~/.fero/config.toml`.
pub fn persist_global_provider_models(
    id: &str,
    models: Vec<fero_protocol::ProviderModelEntry>,
) -> anyhow::Result<PathBuf> {
    let (global_path, mut runtime) = load_global_runtime_config()?;
    if let Some(entry) = runtime.providers.get_mut(id) {
        entry.models = models;
    }
    let serialized = toml::to_string_pretty(&runtime)?;
    atomic_write_string(&global_path, &serialized)?;
    Ok(global_path)
}

/// Persist a provider upsert into `~/.fero/config.toml`.
pub fn persist_global_provider_upsert(
    id: &str,
    entry: fero_protocol::RuntimeProviderConfig,
) -> anyhow::Result<PathBuf> {
    let (global_path, mut runtime) = load_global_runtime_config()?;
    runtime.providers.insert(id.to_string(), entry);
    if runtime.active_provider.is_none() {
        runtime.active_provider = Some(id.to_string());
    }
    let serialized = toml::to_string_pretty(&runtime)?;
    atomic_write_string(&global_path, &serialized)?;
    Ok(global_path)
}

/// Delete a provider from `~/.fero/config.toml`.
pub fn persist_global_provider_delete(id: &str) -> anyhow::Result<PathBuf> {
    let (global_path, mut runtime) = load_global_runtime_config()?;
    runtime.providers.remove(id);
    if runtime.active_provider.as_deref() == Some(id) {
        runtime.active_provider = runtime.providers.keys().next().cloned();
    }
    let serialized = toml::to_string_pretty(&runtime)?;
    atomic_write_string(&global_path, &serialized)?;
    Ok(global_path)
}

/// Persist the global `think_level` into `~/.fero/config.toml`.
pub fn persist_global_think_level(level: fero_protocol::ThinkLevel) -> anyhow::Result<PathBuf> {
    let (global_path, mut runtime) = load_global_runtime_config()?;
    runtime.think_level = level;
    let serialized = toml::to_string_pretty(&runtime)?;
    atomic_write_string(&global_path, &serialized)?;
    Ok(global_path)
}

/// Full zero-config resolution: project root -> dirs -> metadata -> load `.fero/config.toml` -> WorkspaceConfig.
pub async fn resolve_zero_config(project_root: Option<PathBuf>) -> anyhow::Result<WorkspaceConfig> {
    let root = find_project_root(project_root).await?;
    let dirs = resolve_project_dirs(&root);
    let metadata = build_metadata(&dirs);

    let mut config = WorkspaceConfig::zero_config(metadata);
    let runtime = load_runtime_config(&root)?;

    config.max_agent_turns = runtime.max_agent_turns.clamp(10, 150);
    config.max_auto_continues = runtime.max_auto_continues.clamp(0, 15);
    config.max_context_tokens = runtime.max_context_tokens;
    config.compaction_threshold_ratio = runtime.compaction_threshold_ratio;
    config.max_parallel_agents = runtime.max_parallel_agents;
    config.auto_seed_skills_on_project_add = runtime.auto_seed_skills_on_project_add;
    config.stream_enabled = runtime.stream_enabled;
    config.request_timeout_sec = runtime.request_timeout_sec;
    config.shell_default_timeout_ms = runtime.shell_default_timeout_ms;
    config.shell_max_timeout_ms = runtime.shell_max_timeout_ms;
    config.automations_enabled = runtime.automations_enabled;
    config.default_cooldown_sec = runtime.default_cooldown_sec;
    config.default_daily_token_budget = runtime.default_daily_token_budget;
    config.log_level = runtime.log_level.clone();
    config.max_log_file_mb = runtime.max_log_file_mb;
    config.retain_days = runtime.retain_days;
    config.continuation_prompt = runtime.continuation_prompt.clone();
    config.think_level = runtime.think_level;
    config.swarm = runtime.swarm.clone().sanitized();
    config.voice = runtime.voice.clone().sanitized();
    config.interaction = runtime.interaction.clone().sanitized();
    if let Ok(profile) = runtime.default_profile.parse() {
        config.default_profile = profile;
    }

    if !runtime.providers.is_empty() {
        let active_id = runtime
            .active_provider
            .clone()
            .filter(|id| runtime.providers.contains_key(id))
            .or_else(|| runtime.providers.keys().next().cloned());

        let mut ordered_ids: Vec<String> = Vec::new();
        if let Some(ref primary_id) = active_id {
            ordered_ids.push(primary_id.clone());
            if let Some(primary_entry) = runtime.providers.get(primary_id) {
                if let Some(ref fb_id) = primary_entry.fallback {
                    if runtime.providers.contains_key(fb_id) && !ordered_ids.contains(fb_id) {
                        ordered_ids.push(fb_id.clone());
                    }
                }
            }
        }
        let mut remaining: Vec<String> = runtime
            .providers
            .keys()
            .filter(|k| !ordered_ids.contains(k))
            .cloned()
            .collect();
        remaining.sort();
        ordered_ids.extend(remaining);

        let providers: Vec<fero_protocol::ProviderConfig> = ordered_ids
            .iter()
            .filter_map(|id| {
                let entry = runtime.providers.get(id)?;
                let kind = fero_protocol::ProviderKind::parse(&entry.kind)
                    .unwrap_or(fero_protocol::ProviderKind::OpenAiCompat);
                Some(fero_protocol::ProviderConfig {
                    id: id.clone(),
                    kind,
                    base_url: if entry.base_url.trim().is_empty() {
                        None
                    } else {
                        Some(entry.base_url.clone())
                    },
                    model: entry.model.clone(),
                    models: entry.models.clone(),
                    api_key_env: entry.api_key_env.clone(),
                    fallback: entry.fallback.clone(),
                    preset: entry.preset.clone(),
                    context_window: entry.context_window,
                    supports_tools: entry.supports_tools,
                    supports_thinking: entry.supports_thinking,
                    extra_headers: entry.extra_headers.clone(),
                    max_retries: 2,
                    temperature: 0.2,
                    max_tokens: runtime.max_context_tokens,
                })
            })
            .collect();

        if !providers.is_empty() {
            config.active_provider = active_id;
            config.providers = providers;
        }
    } else if let Ok(base_url) = std::env::var("FERO_BASE_URL") {
        let id = std::env::var("FERO_PROVIDER").unwrap_or_else(|_| "env".into());
        let model = std::env::var("FERO_MODEL").unwrap_or_else(|_| "local-model".into());
        config.active_provider = Some(id.clone());
        config.providers = vec![fero_protocol::ProviderConfig {
            id,
            kind: fero_protocol::ProviderKind::OpenAiCompat,
            base_url: Some(base_url),
            model,
            models: Vec::new(),
            api_key_env: Some("FERO_API_KEY".into()),
            fallback: None,
            preset: None,
            context_window: Some(runtime.max_context_tokens),
            supports_tools: Some(true),
            supports_thinking: Some(true),
            extra_headers: std::collections::HashMap::new(),
            max_retries: 2,
            temperature: 0.2,
            max_tokens: runtime.max_context_tokens,
        }];
    }

    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn finds_root_from_cargo_toml() {
        let tmp = TempDir::new().unwrap();
        std::fs::write(
            tmp.path().join("Cargo.toml"),
            "[package]\nname = \"test\"\n",
        )
        .unwrap();
        let root = find_project_root(Some(tmp.path().to_path_buf()))
            .await
            .unwrap();
        let left = root.to_string_lossy().replace("\\\\?\\", "");
        let right = tmp
            .path()
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .replace("\\\\?\\", "");
        assert_eq!(left, right);
    }

    #[tokio::test]
    async fn falls_back_to_cwd() {
        let tmp = TempDir::new().unwrap();
        let root = find_project_root(Some(tmp.path().to_path_buf()))
            .await
            .unwrap();
        let left = root.to_string_lossy().replace("\\\\?\\", "");
        let right = tmp
            .path()
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .replace("\\\\?\\", "");
        assert_eq!(left, right);
    }

    #[test]
    fn dirs_resolve_correctly() {
        let dirs = resolve_project_dirs(Path::new("/home/user/project"));
        assert_eq!(dirs.fero_dir, PathBuf::from("/home/user/project/.fero"));
        assert_eq!(
            dirs.state_dir,
            PathBuf::from("/home/user/project/.fero/state")
        );
        assert_eq!(
            dirs.db_path,
            PathBuf::from("/home/user/project/.fero/state/fero.db")
        );
    }

    #[test]
    fn global_models_apply_across_projects_and_persist_selection() {
        let fake_home = TempDir::new().unwrap();
        let proj_empty = TempDir::new().unwrap();

        let global_fero = fake_home.path().join(".fero");
        std::fs::create_dir_all(&global_fero).unwrap();
        std::fs::write(
            global_fero.join("config.toml"),
            r#"
default_profile = "dev"
active_provider = "local"
max_agent_turns = 24
max_context_tokens = 32768
compaction_threshold_ratio = 0.75

[providers.local]
kind = "openai_compat"
base_url = "http://127.0.0.1:18080/v1"
model = "qwen3.5-9b"
api_key_env = "FERO_LOCAL_API_KEY"
"#,
        )
        .unwrap();

        let prev_home = std::env::var("FERO_HOME").ok();
        std::env::set_var("FERO_HOME", fake_home.path());

        let loaded = load_runtime_config(proj_empty.path()).unwrap();
        assert_eq!(loaded.active_provider.as_deref(), Some("local"));
        assert_eq!(loaded.max_context_tokens, 32768);
        assert_eq!(loaded.providers["local"].model, "qwen3.5-9b");

        persist_global_model_selection("local", "qwen3.5-14b").unwrap();
        let reloaded = load_runtime_config(proj_empty.path()).unwrap();
        assert_eq!(reloaded.providers["local"].model, "qwen3.5-14b");

        match prev_home {
            Some(v) => std::env::set_var("FERO_HOME", v),
            None => std::env::remove_var("FERO_HOME"),
        }
    }
}
