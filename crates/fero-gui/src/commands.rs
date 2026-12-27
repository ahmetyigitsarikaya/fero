//! Thin OS-level Tauri commands for `fero-gui`.
//!
//! Never runs agent loops, tools, or SQLite queries directly — only manages
//! the global `~/.fero/projects.json` registry, native folder dialogs,
//! detached `fero-core` daemon lifecycle, OS explorer opening, and strictly
//! workspace-scoped file reads/writes/HTML preview bundling.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use fero_core::config::{atomic_write_string, normalize_path_string};
use fero_core::projects::ProjectRegistry;
use fero_protocol::{
    DaemonStateFile, JsonRpcRequest, JsonRpcResponse, PermissionProfile, ProjectRecord, RpcId,
};
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use tauri::{LogicalSize, Manager, Size, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_dialog::DialogExt;
use tokio_tungstenite::{connect_async, tungstenite::Message};

const MAX_READ_FILE_BYTES: u64 = 512 * 1024;
const MAX_TREE_DEPTH: usize = 6;
const IGNORED_TREE_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    "dist",
    "build",
];

#[derive(Debug, Clone, Serialize)]
pub struct ProjectEntry {
    #[serde(flatten)]
    pub record: ProjectRecord,
    pub exists: bool,
    pub daemon_running: bool,
    pub ws_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DaemonConnectionInfo {
    pub ws_url: String,
    pub ipc_endpoint: String,
    pub pid: u32,
    pub workspace_root: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileTreeNode {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub extension: Option<String>,
    pub children: Vec<FileTreeNode>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileContentResponse {
    pub path: String,
    pub language: String,
    pub content: String,
    pub size_bytes: usize,
}

/// Normalize a path string for case-insensitive Windows / exact Unix workspace equality checks.
pub fn workspaces_match(expected_root: &Path, reported_root: &str) -> bool {
    let a = normalize_path_string(expected_root);
    let b = normalize_path_string(Path::new(reported_root));
    if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// Read `<project_root>/.fero/state/daemon.json` and verify that its `workspace_root`
/// strictly matches `project_root` (rejecting stale or foreign daemon descriptors).
pub fn read_verified_daemon_state(project_root: &Path) -> Option<DaemonStateFile> {
    let state_path = project_root.join(".fero").join("state").join("daemon.json");
    let bytes = std::fs::read(&state_path).ok()?;
    let state = serde_json::from_slice::<DaemonStateFile>(&bytes).ok()?;
    if !workspaces_match(project_root, &state.workspace_root) {
        return None;
    }
    Some(state)
}

/// Probe `daemon.health` over WebSocket with a short bounded timeout.
async fn probe_daemon_ws(ws_url: &str, timeout: Duration) -> bool {
    let Ok(Ok((mut ws, _))) = tokio::time::timeout(timeout, connect_async(ws_url)).await else {
        return false;
    };
    let req = JsonRpcRequest::new(
        RpcId::String("gui-health".into()),
        "daemon.health",
        serde_json::json!({}),
    );
    let Ok(payload) = serde_json::to_string(&req) else {
        return false;
    };
    if ws.send(Message::Text(payload.into())).await.is_err() {
        return false;
    }
    let received = tokio::time::timeout(timeout, async {
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            if let Ok(resp) = serde_json::from_str::<JsonRpcResponse>(&text) {
                return !resp.is_error();
            }
        }
        false
    })
    .await;
    matches!(received, Ok(true))
}

/// Locate the sibling `fero-core` binary (env override > exe sibling > Cargo target > PATH).
pub fn resolve_fero_core_binary() -> PathBuf {
    if let Ok(explicit) = std::env::var("FERO_CORE_BIN") {
        let p = PathBuf::from(explicit);
        if p.exists() {
            return p;
        }
    }
    let exe_name = if cfg!(windows) {
        "fero-core.exe"
    } else {
        "fero-core"
    };
    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(dir) = current_exe.parent() {
            let sibling = dir.join(exe_name);
            if sibling.exists() {
                return sibling;
            }
            if let Some(parent) = dir.parent() {
                let parent_sibling = parent.join(exe_name);
                if parent_sibling.exists() {
                    return parent_sibling;
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for profile in ["debug", "release"] {
            let candidate = cwd.join("target").join(profile).join(exe_name);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    PathBuf::from(exe_name)
}

#[tauri::command]
pub async fn list_projects() -> Result<Vec<ProjectEntry>, String> {
    let registry = ProjectRegistry::default_registry().map_err(|e| e.to_string())?;
    let items = registry.list().map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let root = PathBuf::from(&item.record.root_path);
        let (daemon_running, ws_url) = if item.exists {
            if let Some(state) = read_verified_daemon_state(&root) {
                let alive = probe_daemon_ws(&state.ws_url, Duration::from_millis(450)).await;
                if alive {
                    (true, Some(state.ws_url))
                } else {
                    (false, None)
                }
            } else {
                (false, None)
            }
        } else {
            (false, None)
        };
        out.push(ProjectEntry {
            record: item.record,
            exists: item.exists,
            daemon_running,
            ws_url,
        });
    }
    Ok(out)
}

#[tauri::command]
pub async fn pick_project_folder(app: tauri::AppHandle) -> Result<Option<String>, String> {
    let picked = tokio::task::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
        .await
        .map_err(|e| format!("dialog task failed: {e}"))?;
    Ok(picked
        .and_then(|fp| fp.into_path().ok())
        .map(|p| normalize_path_string(&p)))
}

#[tauri::command]
pub fn add_project(
    path: String,
    name: Option<String>,
    default_profile: Option<String>,
    seed_skills: Option<bool>,
) -> Result<ProjectRecord, String> {
    let registry = ProjectRegistry::default_registry().map_err(|e| e.to_string())?;
    let profile = default_profile
        .as_deref()
        .and_then(|p| p.parse::<PermissionProfile>().ok());
    registry
        .register_with_options(
            Path::new(&path),
            name.as_deref(),
            profile,
            None,
            seed_skills.unwrap_or(true),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remove_project(name_or_id: String) -> Result<(), String> {
    let registry = ProjectRegistry::default_registry().map_err(|e| e.to_string())?;
    registry.remove(&name_or_id).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn ensure_project_daemon(
    project_root: String,
    mock: Option<bool>,
) -> Result<DaemonConnectionInfo, String> {
    let raw_root = PathBuf::from(&project_root);
    if !raw_root.is_dir() {
        return Err(format!("Project directory does not exist: {project_root}"));
    }
    let root = raw_root.canonicalize().unwrap_or(raw_root);
    let normalized_root = normalize_path_string(&root);

    let core_bin = resolve_fero_core_binary();
    let core_bin_mtime = std::fs::metadata(&core_bin)
        .and_then(|m| m.modified())
        .ok()
        .map(chrono::DateTime::<chrono::Utc>::from);

    if let Some(state) = read_verified_daemon_state(&root) {
        let is_stale_binary = core_bin_mtime
            .map(|bin_ts| state.started_at < bin_ts)
            .unwrap_or(false);
        if !is_stale_binary && probe_daemon_ws(&state.ws_url, Duration::from_millis(1200)).await {
            return Ok(DaemonConnectionInfo {
                ws_url: state.ws_url,
                ipc_endpoint: state.ipc_endpoint,
                pid: state.pid,
                workspace_root: normalized_root,
            });
        }
        if is_stale_binary {
            // Gracefully stop the older daemon binary so we always speak the latest RPC schema.
            let _ = stop_project_daemon(normalized_root.clone()).await;
        }
    }
    let stale = root.join(".fero").join("state").join("daemon.json");
    if stale.exists() {
        let _ = tokio::fs::remove_file(&stale).await;
    }

    let spawn_cwd = strip_verbatim_prefix(&root);
    let mut cmd = std::process::Command::new(&core_bin);
    cmd.args(["--port", "0", "--foreground", "--workspace"])
        .arg(&normalized_root)
        .current_dir(&spawn_cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if mock.unwrap_or(false) {
        cmd.arg("--mock");
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
    }

    cmd.spawn()
        .map_err(|e| format!("Failed to spawn fero-core ({}): {e}", core_bin.display()))?;

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Some(state) = read_verified_daemon_state(&root) {
            if probe_daemon_ws(&state.ws_url, Duration::from_millis(800)).await {
                return Ok(DaemonConnectionInfo {
                    ws_url: state.ws_url,
                    ipc_endpoint: state.ipc_endpoint,
                    pid: state.pid,
                    workspace_root: normalized_root,
                });
            }
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }

    Err(format!(
        "Timed out waiting for fero-core daemon in {normalized_root}"
    ))
}

#[tauri::command]
pub async fn stop_project_daemon(project_root: String) -> Result<(), String> {
    let root = PathBuf::from(&project_root);
    let state_path = root.join(".fero").join("state").join("daemon.json");
    let Some(state) = read_verified_daemon_state(&root) else {
        return Ok(());
    };

    if let Ok(Ok((mut ws, _))) =
        tokio::time::timeout(Duration::from_secs(2), connect_async(&state.ws_url)).await
    {
        let req = JsonRpcRequest::new(
            RpcId::String("gui-shutdown".into()),
            "daemon.shutdown",
            serde_json::json!({}),
        );
        if let Ok(payload) = serde_json::to_string(&req) {
            let _ = ws.send(Message::Text(payload.into())).await;
            let _ = tokio::time::timeout(Duration::from_secs(2), ws.next()).await;
        }
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && state_path.exists() {
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    if state_path.exists() {
        let _ = tokio::fs::remove_file(&state_path).await;
    }
    Ok(())
}

fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

#[tauri::command]
pub fn open_path_in_os(path: String) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Path or URL cannot be empty".into());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("Path or URL contains invalid control characters".into());
    }

    let lower = trimmed.to_ascii_lowercase();
    let is_web_url = lower.starts_with("http://") || lower.starts_with("https://");

    if is_web_url {
        if trimmed.chars().any(|c| {
            c.is_whitespace() || matches!(c, '&' | '|' | '<' | '>' | '^' | '"' | '`' | ';')
        }) {
            return Err("URL contains unsafe characters".into());
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            std::process::Command::new("cmd")
                .args(["/C", "start", "", trimmed])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|e| format!("Failed to open URL in browser: {e}"))?;
        }
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open")
                .arg(trimmed)
                .spawn()
                .map_err(|e| format!("Failed to open URL in browser: {e}"))?;
        }
        #[cfg(target_os = "linux")]
        {
            std::process::Command::new("xdg-open")
                .arg(trimmed)
                .spawn()
                .map_err(|e| format!("Failed to open URL in browser: {e}"))?;
        }
        return Ok(());
    }

    let p = PathBuf::from(trimmed);
    if !p.exists() {
        return Err(format!("Path does not exist: {path}"));
    }
    #[cfg(target_os = "windows")]
    {
        let win_path = trimmed
            .strip_prefix(r"\\?\")
            .unwrap_or(trimmed)
            .replace('/', "\\");
        std::process::Command::new("explorer")
            .arg(&win_path)
            .spawn()
            .map_err(|e| format!("Failed to open Explorer: {e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&p)
            .spawn()
            .map_err(|e| format!("Failed to open Finder: {e}"))?;
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(&p)
            .spawn()
            .map_err(|e| format!("Failed to open file manager: {e}"))?;
    }
    Ok(())
}

// =================== Workspace-Scoped File Explorer, Editor & HTML Preview ===================

fn validate_inside_root(root: &Path, relative_path: &str) -> Result<(PathBuf, PathBuf), String> {
    let canon_root = root
        .canonicalize()
        .map_err(|e| format!("Invalid project root: {e}"))?;
    if relative_path.trim().is_empty() {
        return Err("File path cannot be empty".into());
    }
    let rel = Path::new(relative_path);
    if rel.is_absolute() {
        return Err("Absolute paths are not permitted".into());
    }
    for comp in rel.components() {
        if matches!(comp, std::path::Component::ParentDir) {
            return Err("Path traversal ('..') is not permitted".into());
        }
    }
    let joined = canon_root.join(rel);
    Ok((canon_root, joined))
}

fn detect_language(path: &Path) -> String {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "py" => "python",
        "html" | "htm" => "html",
        "css" => "css",
        "json" => "json",
        "toml" => "toml",
        "md" | "markdown" => "markdown",
        _ => "text",
    }
    .to_string()
}

fn walk_tree(root: &Path, dir: &Path, depth: usize) -> Vec<FileTreeNode> {
    if depth > MAX_TREE_DEPTH {
        return Vec::new();
    }
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut nodes = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let is_dir = path.is_dir();

        if is_dir && IGNORED_TREE_DIRS.contains(&name.as_str()) {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if rel == ".fero/state" || rel.starts_with(".fero/state/") {
            continue;
        }

        let children = if is_dir {
            walk_tree(root, &path, depth + 1)
        } else {
            Vec::new()
        };
        let extension = if is_dir {
            None
        } else {
            path.extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
        };
        nodes.push(FileTreeNode {
            name,
            path: rel,
            is_dir,
            extension,
            children,
        });
    }

    nodes.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a
            .name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase()),
    });
    nodes
}

#[tauri::command]
pub fn read_project_tree(project_root: String) -> Result<Vec<FileTreeNode>, String> {
    let root = PathBuf::from(&project_root)
        .canonicalize()
        .map_err(|e| format!("Invalid project root: {e}"))?;
    Ok(walk_tree(&root, &root, 0))
}

#[tauri::command]
pub fn read_project_file(
    project_root: String,
    relative_path: String,
) -> Result<FileContentResponse, String> {
    let (canon_root, joined) = validate_inside_root(Path::new(&project_root), &relative_path)?;
    let canon_file = joined
        .canonicalize()
        .map_err(|e| format!("Cannot read '{relative_path}': {e}"))?;
    if !canon_file.starts_with(&canon_root) {
        return Err("File path escapes project root".into());
    }
    if canon_file.is_dir() {
        return Err(format!("'{relative_path}' is a directory"));
    }
    let meta = std::fs::metadata(&canon_file).map_err(|e| e.to_string())?;
    if meta.len() > MAX_READ_FILE_BYTES {
        return Err(format!(
            "File exceeds {} KB preview limit ({} bytes)",
            MAX_READ_FILE_BYTES / 1024,
            meta.len()
        ));
    }
    let bytes = std::fs::read(&canon_file).map_err(|e| e.to_string())?;
    let content = String::from_utf8(bytes)
        .map_err(|_| format!("'{relative_path}' is not valid UTF-8 text"))?;
    Ok(FileContentResponse {
        path: relative_path.replace('\\', "/"),
        language: detect_language(&canon_file),
        size_bytes: content.len(),
        content,
    })
}

#[tauri::command]
pub fn write_project_file(
    project_root: String,
    relative_path: String,
    content: String,
) -> Result<(), String> {
    let (canon_root, joined) = validate_inside_root(Path::new(&project_root), &relative_path)?;
    if let Some(parent) = joined.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let canon_parent = parent.canonicalize().map_err(|e| e.to_string())?;
        if !canon_parent.starts_with(&canon_root) {
            return Err("Target directory escapes project root".into());
        }
    }
    atomic_write_string(&joined, &content).map_err(|e| e.to_string())?;
    Ok(())
}

/// Read an HTML file inside `project_root` and inline local relative `<link rel="stylesheet" href="...">`
/// and `<script src="...">` assets so the Preview tab renders cleanly inside a sandboxed `iframe srcDoc`.
#[tauri::command]
pub fn build_html_preview_bundle(
    project_root: String,
    relative_html_path: String,
) -> Result<String, String> {
    let (canon_root, joined) = validate_inside_root(Path::new(&project_root), &relative_html_path)?;
    let canon_html = joined
        .canonicalize()
        .map_err(|e| format!("Cannot read '{relative_html_path}': {e}"))?;
    if !canon_html.starts_with(&canon_root) {
        return Err("HTML path escapes project root".into());
    }
    let html_dir = canon_html.parent().unwrap_or(&canon_root);
    let mut html = std::fs::read_to_string(&canon_html).map_err(|e| e.to_string())?;

    // Inline relative stylesheet <link ... href="foo.css" ...>
    let mut result = String::with_capacity(html.len());
    let mut cursor = 0usize;
    while let Some(link_pos) = html[cursor..].to_ascii_lowercase().find("<link") {
        let abs_start = cursor + link_pos;
        let Some(tag_end_rel) = html[abs_start..].find('>') else {
            break;
        };
        let abs_end = abs_start + tag_end_rel + 1;
        let tag = &html[abs_start..abs_end];
        let tag_lower = tag.to_ascii_lowercase();
        let is_stylesheet = tag_lower.contains("stylesheet");
        let href = extract_attr(tag, "href");

        if is_stylesheet {
            if let Some(href_val) = href.filter(|h| is_local_relative_ref(h)) {
                if let Some(css) = read_safe_sibling(&canon_root, html_dir, &href_val) {
                    result.push_str(&html[cursor..abs_start]);
                    result.push_str("<style>\n");
                    result.push_str(&css);
                    result.push_str("\n</style>");
                    cursor = abs_end;
                    continue;
                }
            }
        }
        result.push_str(&html[cursor..abs_end]);
        cursor = abs_end;
    }
    result.push_str(&html[cursor..]);
    html = result;

    // Inline relative <script ... src="foo.js"></script>
    let mut js_result = String::with_capacity(html.len());
    let mut j_cursor = 0usize;
    while let Some(sc_pos) = html[j_cursor..].to_ascii_lowercase().find("<script") {
        let abs_start = j_cursor + sc_pos;
        let Some(open_end_rel) = html[abs_start..].find('>') else {
            break;
        };
        let open_end = abs_start + open_end_rel + 1;
        let open_tag = &html[abs_start..open_end];
        let Some(close_rel) = html[open_end..].to_ascii_lowercase().find("</script>") else {
            break;
        };
        let abs_close_end = open_end + close_rel + "</script>".len();

        if let Some(src_val) = extract_attr(open_tag, "src").filter(|s| is_local_relative_ref(s)) {
            if let Some(js) = read_safe_sibling(&canon_root, html_dir, &src_val) {
                let escaped_js = escape_inline_script(&js);
                js_result.push_str(&html[j_cursor..abs_start]);
                js_result.push_str("<script>\n");
                js_result.push_str(&escaped_js);
                js_result.push_str("\n</script>");
                j_cursor = abs_close_end;
                continue;
            }
        }
        js_result.push_str(&html[j_cursor..abs_close_end]);
        j_cursor = abs_close_end;
    }
    js_result.push_str(&html[j_cursor..]);

    Ok(js_result)
}

fn escape_inline_script(js: &str) -> String {
    let lower = js.to_ascii_lowercase();
    let needle = "</script";
    let mut out = String::with_capacity(js.len());
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find(needle) {
        let idx = cursor + rel;
        out.push_str(&js[cursor..idx]);
        out.push_str(r"<\/");
        out.push_str(&js[idx + 2..idx + needle.len()]);
        cursor = idx + needle.len();
    }
    out.push_str(&js[cursor..]);
    out
}

fn is_local_relative_ref(val: &str) -> bool {
    let lower = val.trim().to_ascii_lowercase();
    !lower.is_empty()
        && !lower.starts_with("http://")
        && !lower.starts_with("https://")
        && !lower.starts_with("//")
        && !lower.starts_with("data:")
}

fn extract_attr(tag: &str, attr_name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let idx = lower.find(&needle)?;
    let rest = tag[idx + needle.len()..].trim_start();
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let after = &rest[1..];
        let end = after.find(quote)?;
        Some(after[..end].to_string())
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

fn read_safe_sibling(canon_root: &Path, base_dir: &Path, rel: &str) -> Option<String> {
    let clean = rel.split('?').next().unwrap_or(rel);
    let candidate = base_dir.join(clean).canonicalize().ok()?;
    if !candidate.starts_with(canon_root) || !candidate.is_file() {
        return None;
    }
    std::fs::read_to_string(candidate).ok()
}

const INTERACTION_OVERLAY_LABEL: &str = "fero-interaction-overlay";
const INTERACTION_HUD_LABEL: &str = "fero-interaction-hud";
const INTERACTION_APP_LABEL: &str = "fero-interaction-app";
const INTERACTION_APP_WIDTH: f64 = 420.0;
const INTERACTION_APP_HEIGHT: f64 = 660.0;
const HUD_COLLAPSED_WIDTH: f64 = 340.0;
const HUD_COLLAPSED_HEIGHT: f64 = 72.0;
const HUD_EXPANDED_WIDTH: f64 = 440.0;
const HUD_EXPANDED_HEIGHT: f64 = 560.0;
const HUD_TOP_MARGIN: f64 = 14.0;
const FALLBACK_MONITOR_WIDTH: f64 = 1920.0;
const FALLBACK_MONITOR_HEIGHT: f64 = 1080.0;

fn encode_query_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.as_bytes() {
        let is_unreserved =
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(*byte as char);
        } else {
            out.push('%');
            let hi = (byte >> 4) & 0x0f;
            let lo = byte & 0x0f;
            out.push(
                char::from_digit(u32::from(hi), 16)
                    .unwrap_or('0')
                    .to_ascii_uppercase(),
            );
            out.push(
                char::from_digit(u32::from(lo), 16)
                    .unwrap_or('0')
                    .to_ascii_uppercase(),
            );
        }
    }
    out
}

fn primary_monitor_logical_size(app: &tauri::AppHandle) -> (f64, f64) {
    if let Ok(Some(monitor)) = app.primary_monitor() {
        let logical = monitor.size().to_logical::<f64>(monitor.scale_factor());
        if logical.width > 0.0 && logical.height > 0.0 {
            return (logical.width, logical.height);
        }
    }
    (FALLBACK_MONITOR_WIDTH, FALLBACK_MONITOR_HEIGHT)
}

fn build_interaction_url(
    window_mode: &str,
    ws_url: Option<&str>,
    include_ws_url_alias: bool,
) -> String {
    match ws_url.map(str::trim).filter(|s| !s.is_empty()) {
        Some(ws) => {
            let encoded_ws = encode_query_component(ws);
            if include_ws_url_alias {
                format!("index.html?window={window_mode}&ws={encoded_ws}&ws_url={encoded_ws}")
            } else {
                format!("index.html?window={window_mode}&ws={encoded_ws}")
            }
        }
        None => format!("index.html?window={window_mode}"),
    }
}

fn ensure_interaction_hud_window(
    app: &tauri::AppHandle,
    ws_url: Option<&str>,
) -> Result<(), String> {
    if let Some(hud) = app.get_webview_window(INTERACTION_HUD_LABEL) {
        hud.show()
            .map_err(|e| format!("Failed to show interaction HUD window: {e}"))?;
        return Ok(());
    }

    let (monitor_w, _) = primary_monitor_logical_size(app);
    let hud_url = build_interaction_url("hud", ws_url, false);
    let hud_x = ((monitor_w - HUD_COLLAPSED_WIDTH) / 2.0).max(0.0);
    WebviewWindowBuilder::new(
        app,
        INTERACTION_HUD_LABEL,
        WebviewUrl::App(PathBuf::from(hud_url)),
    )
    .title("Fero Interaction HUD")
    .transparent(true)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(false)
    .shadow(false)
    .inner_size(HUD_COLLAPSED_WIDTH, HUD_COLLAPSED_HEIGHT)
    .position(hud_x, HUD_TOP_MARGIN)
    .build()
    .map_err(|e| format!("Failed to create interaction HUD window: {e}"))?;

    Ok(())
}

fn ensure_interaction_app_window(
    app: &tauri::AppHandle,
    ws_url: Option<&str>,
) -> Result<(), String> {
    if let Some(companion) = app.get_webview_window(INTERACTION_APP_LABEL) {
        companion
            .show()
            .map_err(|e| format!("Failed to show interaction app window: {e}"))?;
        companion
            .set_focus()
            .map_err(|e| format!("Failed to focus interaction app window: {e}"))?;
        return Ok(());
    }

    let app_url = build_interaction_url("interaction-app", ws_url, true);
    let companion = WebviewWindowBuilder::new(
        app,
        INTERACTION_APP_LABEL,
        WebviewUrl::App(PathBuf::from(app_url)),
    )
    .title("Fero Companion")
    .transparent(false)
    .decorations(false)
    .background_color(tauri::window::Color(8, 11, 18, 255))
    .skip_taskbar(false)
    .resizable(true)
    .visible(true)
    .inner_size(INTERACTION_APP_WIDTH, INTERACTION_APP_HEIGHT)
    .build()
    .map_err(|e| format!("Failed to create interaction app window: {e}"))?;

    companion
        .set_focus()
        .map_err(|e| format!("Failed to focus interaction app window: {e}"))?;

    Ok(())
}

#[tauri::command]
pub async fn open_interaction_windows(app: tauri::AppHandle, ws_url: String) -> Result<(), String> {
    let (monitor_w, monitor_h) = primary_monitor_logical_size(&app);

    if let Some(overlay) = app.get_webview_window(INTERACTION_OVERLAY_LABEL) {
        overlay
            .set_ignore_cursor_events(true)
            .map_err(|e| format!("Failed to set overlay click-through: {e}"))?;
        overlay
            .show()
            .map_err(|e| format!("Failed to show overlay window: {e}"))?;
    } else {
        let overlay_url = build_interaction_url("overlay", Some(&ws_url), false);
        let overlay = WebviewWindowBuilder::new(
            &app,
            INTERACTION_OVERLAY_LABEL,
            WebviewUrl::App(PathBuf::from(overlay_url)),
        )
        .title("Fero Interaction Overlay")
        .transparent(true)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focusable(false)
        .shadow(false)
        .inner_size(monitor_w, monitor_h)
        .position(0.0, 0.0)
        .build()
        .map_err(|e| format!("Failed to create interaction overlay window: {e}"))?;

        overlay
            .set_ignore_cursor_events(true)
            .map_err(|e| format!("Failed to enable overlay click-through: {e}"))?;
    }

    ensure_interaction_hud_window(&app, Some(&ws_url))?;

    Ok(())
}

#[tauri::command]
pub async fn open_interaction_app(
    app: tauri::AppHandle,
    ws_url: Option<String>,
) -> Result<(), String> {
    ensure_interaction_app_window(&app, ws_url.as_deref())
}

#[tauri::command]
pub async fn minimize_interaction_to_hud(
    app: tauri::AppHandle,
    ws_url: Option<String>,
) -> Result<(), String> {
    if let Some(companion) = app.get_webview_window(INTERACTION_APP_LABEL) {
        companion
            .hide()
            .map_err(|e| format!("Failed to hide interaction app window: {e}"))?;
    }
    ensure_interaction_hud_window(&app, ws_url.as_deref())
}

#[tauri::command]
pub async fn expand_interaction_from_hud(
    app: tauri::AppHandle,
    ws_url: Option<String>,
) -> Result<(), String> {
    ensure_interaction_app_window(&app, ws_url.as_deref())?;
    if let Some(hud) = app.get_webview_window(INTERACTION_HUD_LABEL) {
        hud.hide()
            .map_err(|e| format!("Failed to hide interaction HUD window: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
pub async fn set_interaction_app_always_on_top(
    app: tauri::AppHandle,
    always_on_top: bool,
) -> Result<(), String> {
    if let Some(companion) = app.get_webview_window(INTERACTION_APP_LABEL) {
        companion
            .set_always_on_top(always_on_top)
            .map_err(|e| format!("Failed to update interaction app always-on-top: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
pub async fn close_interaction_windows(app: tauri::AppHandle) -> Result<(), String> {
    for label in [INTERACTION_OVERLAY_LABEL, INTERACTION_HUD_LABEL] {
        if let Some(win) = app.get_webview_window(label) {
            win.close()
                .map_err(|e| format!("Failed to close '{label}': {e}"))?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn set_interaction_hud_expanded(
    app: tauri::AppHandle,
    expanded: bool,
) -> Result<(), String> {
    let Some(hud) = app.get_webview_window(INTERACTION_HUD_LABEL) else {
        return Err("Interaction HUD window is not open".into());
    };
    let (width, height) = if expanded {
        (HUD_EXPANDED_WIDTH, HUD_EXPANDED_HEIGHT)
    } else {
        (HUD_COLLAPSED_WIDTH, HUD_COLLAPSED_HEIGHT)
    };
    let (monitor_w, _) = primary_monitor_logical_size(&app);
    let hud_x = ((monitor_w - width) / 2.0).max(0.0);
    hud.set_size(Size::Logical(LogicalSize::new(width, height)))
        .map_err(|e| format!("Failed to resize interaction HUD: {e}"))?;
    let _ = hud.set_position(tauri::Position::Logical(tauri::LogicalPosition::new(
        hud_x,
        HUD_TOP_MARGIN,
    )));
    if expanded {
        let _ = hud.set_focus();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn project_registry_helpers_roundtrip_with_isolated_fero_home() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        let registry_path = home.path().join(".fero").join("projects.json");
        let reg = ProjectRegistry::with_path(registry_path);

        let added = reg
            .register(
                proj.path(),
                Some("gui-test"),
                Some(PermissionProfile::Dev),
                None,
            )
            .unwrap();
        assert_eq!(added.name, "gui-test");
        assert_eq!(added.default_profile, PermissionProfile::Dev);

        let list = reg.list().unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].exists);

        assert!(reg.remove("gui-test").unwrap());
        assert!(reg.list().unwrap().is_empty());
        assert!(proj.path().exists());
    }

    #[test]
    fn daemon_state_file_rejects_mismatched_workspace_root() {
        let proj_a = TempDir::new().unwrap();
        let proj_b = TempDir::new().unwrap();
        let state_dir_a = proj_a.path().join(".fero").join("state");
        std::fs::create_dir_all(&state_dir_a).unwrap();

        // Write a daemon.json inside proj_a that mistakenly points to proj_b
        let foreign_state = DaemonStateFile {
            pid: 4242,
            version: "0.1.0".into(),
            workspace_root: proj_b.path().to_string_lossy().to_string(),
            ws_url: "ws://127.0.0.1:47831/ws".into(),
            ipc_endpoint: r"\\.\pipe\fero-abcdef123456".into(),
            started_at: chrono::Utc::now(),
        };
        std::fs::write(
            state_dir_a.join("daemon.json"),
            serde_json::to_vec_pretty(&foreign_state).unwrap(),
        )
        .unwrap();

        assert!(
            read_verified_daemon_state(proj_a.path()).is_none(),
            "must reject daemon.json whose workspace_root does not match requested project_root"
        );

        // Now write a matching daemon.json for proj_a
        let matching_state = DaemonStateFile {
            workspace_root: proj_a.path().to_string_lossy().to_string(),
            ..foreign_state
        };
        std::fs::write(
            state_dir_a.join("daemon.json"),
            serde_json::to_vec_pretty(&matching_state).unwrap(),
        )
        .unwrap();

        let parsed =
            read_verified_daemon_state(proj_a.path()).expect("should accept matching root");
        assert_eq!(parsed.pid, 4242);

        let bin = resolve_fero_core_binary();
        assert!(!bin.as_os_str().is_empty());
    }

    #[test]
    fn html_preview_bundle_inlines_local_css_and_blocks_traversal() {
        let proj = TempDir::new().unwrap();
        std::fs::write(
            proj.path().join("styles.css"),
            "body { background: #090A0D; }",
        )
        .unwrap();
        std::fs::write(
            proj.path().join("index.html"),
            r#"<!doctype html><html><head><link rel="stylesheet" href="styles.css"></head><body>Hi</body></html>"#,
        )
        .unwrap();

        let bundled = build_html_preview_bundle(
            proj.path().to_string_lossy().to_string(),
            "index.html".into(),
        )
        .unwrap();
        assert!(bundled.contains("<style>"));
        assert!(bundled.contains("background: #090A0D"));

        // Path traversal must be rejected
        assert!(read_project_file(
            proj.path().to_string_lossy().to_string(),
            "../secret.txt".into()
        )
        .is_err());
    }

    #[test]
    fn html_preview_bundle_escapes_closing_script_tags_and_strips_verbatim_prefix() {
        let proj = TempDir::new().unwrap();
        std::fs::write(
            proj.path().join("app.js"),
            r#"const html = "</script><SCRIPT>alert(1)</SCRIPT>";"#,
        )
        .unwrap();
        std::fs::write(
            proj.path().join("index.html"),
            r#"<!doctype html><html><body><script src="app.js"></script></body></html>"#,
        )
        .unwrap();

        let bundled = build_html_preview_bundle(
            proj.path().to_string_lossy().to_string(),
            "index.html".into(),
        )
        .unwrap();
        assert!(!bundled.contains(r#""</script>"#));
        assert!(bundled.contains(r#"<\/script>"#));
        assert!(bundled.contains(r#"<\/SCRIPT>"#));

        let stripped = strip_verbatim_prefix(Path::new(r"\\?\C:\Users\demo\proj"));
        assert_eq!(stripped, PathBuf::from(r"C:\Users\demo\proj"));
    }

    #[test]
    fn encode_query_component_percent_encodes_ws_url() {
        assert_eq!(
            encode_query_component("ws://127.0.0.1:47831/ws"),
            "ws%3A%2F%2F127.0.0.1%3A47831%2Fws"
        );
        assert_eq!(encode_query_component("abc-XYZ_012.~"), "abc-XYZ_012.~");
    }

    #[test]
    fn open_path_in_os_rejects_shell_metacharacters_in_url() {
        for bad in [
            "https://example.com&calc.exe",
            "http://example.com|dir",
            "https://example.com\"foo",
            "https://example.com ^test",
        ] {
            assert!(
                open_path_in_os(bad.to_string()).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }
}
