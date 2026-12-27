//! Sandboxed Chromium (CDP) browser manager with live JPEG screencast,
//! soft glowing blue AI cursor animations, console/network diagnostics,
//! and interactive user pause/takeover controls.

mod actions;
pub mod cdp;
pub mod cursor;
pub mod provider;
mod session;
mod snapshot;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use fero_protocol::DaemonEvent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{watch, Mutex};
use tokio::task::JoinHandle;

use crate::bus::EventBus;
use crate::error::{CoreError, Result};
use crate::process_util::WindowsJobObject;

use self::cdp::CdpClient;
use self::snapshot::eval_js_value;

pub(super) const DEFAULT_VIEWPORT_WIDTH: u32 = 1280;
pub(super) const DEFAULT_VIEWPORT_HEIGHT: u32 = 800;
pub(super) const MAX_CONSOLE_ENTRIES: usize = 200;
pub(super) const MAX_NETWORK_ERRORS: usize = 200;
pub(super) const FRAME_THROTTLE_MS: u64 = 120;

/// Snapshot of the current sandboxed browser session status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserStatus {
    pub active: bool,
    pub url: String,
    pub title: String,
    pub paused_by_user: bool,
    pub headless: bool,
    pub console_error_count: usize,
    pub network_error_count: usize,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub binary_path: Option<String>,
}

/// Captured browser console entry or uncaught runtime exception.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserConsoleEntry {
    pub level: String,
    pub text: String,
    pub source: Option<String>,
    pub timestamp_ms: i64,
}

/// Captured failed network request or HTTP >= 400 response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserNetworkError {
    pub url: String,
    pub status: Option<u16>,
    pub error_text: String,
    pub timestamp_ms: i64,
}

/// Discover an installed Chromium-family browser binary on the host machine.
pub fn discover_chromium_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("FERO_BROWSER_PATH") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    #[cfg(windows)]
    {
        let mut candidates: Vec<PathBuf> = Vec::new();
        for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
            if let Ok(base) = std::env::var(env_key) {
                let root = PathBuf::from(base);
                candidates.push(root.join(r"Google\Chrome\Application\chrome.exe"));
                candidates.push(root.join(r"Microsoft\Edge\Application\msedge.exe"));
                candidates.push(root.join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
                candidates.push(root.join(r"Chromium\Application\chrome.exe"));
            }
        }
        for candidate in candidates {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        for name in ["chrome", "msedge", "chromium", "brave"] {
            if let Ok(found) = which::which(name) {
                return Some(found);
            }
        }
        None
    }

    #[cfg(target_os = "macos")]
    {
        let candidates = [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        ];
        for path in candidates {
            let candidate = PathBuf::from(path);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        for name in [
            "google-chrome",
            "chromium",
            "microsoft-edge",
            "brave-browser",
        ] {
            if let Ok(found) = which::which(name) {
                return Some(found);
            }
        }
        None
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        for name in [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "brave-browser",
        ] {
            if let Ok(found) = which::which(name) {
                return Some(found);
            }
        }
        None
    }
}

pub(super) struct BrowserRuntimeState {
    active: bool,
    headless: bool,
    url: String,
    title: String,
    viewport_width: u32,
    viewport_height: u32,
    cursor_x: f64,
    cursor_y: f64,
    action_label: Option<String>,
    binary_path: Option<String>,
    profile_dir: Option<PathBuf>,
    child: Option<tokio::process::Child>,
    child_pid: Option<u32>,
    #[allow(dead_code)]
    job: Option<WindowsJobObject>,
    cdp: Option<CdpClient>,
    event_task: Option<JoinHandle<()>>,
    console_entries: VecDeque<BrowserConsoleEntry>,
    network_errors: VecDeque<BrowserNetworkError>,
    element_coords: HashMap<usize, (f64, f64, String)>,
}

impl Default for BrowserRuntimeState {
    fn default() -> Self {
        Self {
            active: false,
            headless: true,
            url: String::new(),
            title: String::new(),
            viewport_width: DEFAULT_VIEWPORT_WIDTH,
            viewport_height: DEFAULT_VIEWPORT_HEIGHT,
            cursor_x: 64.0,
            cursor_y: 64.0,
            action_label: None,
            binary_path: None,
            profile_dir: None,
            child: None,
            child_pid: None,
            job: None,
            cdp: None,
            event_task: None,
            console_entries: VecDeque::new(),
            network_errors: VecDeque::new(),
            element_coords: HashMap::new(),
        }
    }
}

pub(super) struct BrowserManagerInner {
    workspace_root: PathBuf,
    bus: EventBus,
    paused_tx: watch::Sender<bool>,
    state: Mutex<BrowserRuntimeState>,
}

/// Cloneable manager owning a single sandboxed Chromium instance per workspace.
#[derive(Clone)]
pub struct BrowserManager {
    inner: Arc<BrowserManagerInner>,
}

impl BrowserManager {
    /// Construct a new inactive `BrowserManager`.
    pub fn new(workspace_root: PathBuf, bus: EventBus) -> Self {
        let (paused_tx, _paused_rx) = watch::channel(false);
        Self {
            inner: Arc::new(BrowserManagerInner {
                workspace_root,
                bus,
                paused_tx,
                state: Mutex::new(BrowserRuntimeState::default()),
            }),
        }
    }

    /// Return the current browser session status.
    pub async fn status(&self) -> BrowserStatus {
        let paused_by_user = *self.inner.paused_tx.borrow();
        let guard = self.inner.state.lock().await;
        build_status(&guard, paused_by_user)
    }

    /// Pause or resume AI actions so the user can take direct control of the live browser.
    pub async fn set_paused(&self, paused: bool) -> BrowserStatus {
        let _ = self.inner.paused_tx.send(paused);
        let status = self.status().await;
        self.emit_state_changed(&status).await;
        status
    }

    pub(super) async fn wait_if_paused(&self) -> Result<()> {
        let mut rx = self.inner.paused_tx.subscribe();
        while *rx.borrow_and_update() {
            let active = {
                let guard = self.inner.state.lock().await;
                guard.active
            };
            if !active {
                return Err(CoreError::SandboxFailed(
                    "browser session was closed while paused".to_string(),
                ));
            }
            if rx.changed().await.is_err() {
                break;
            }
        }
        Ok(())
    }

    pub(super) async fn ensure_cdp(&self) -> Result<CdpClient> {
        let guard = self.inner.state.lock().await;
        if !guard.active {
            return Err(CoreError::SandboxFailed(
                "browser is not active; call browser_open first".to_string(),
            ));
        }
        guard.cdp.clone().ok_or_else(|| {
            CoreError::SandboxFailed("CDP client is not connected; call browser_open".to_string())
        })
    }

    pub(super) async fn emit_state_changed(&self, status: &BrowserStatus) {
        let _ = self
            .inner
            .bus
            .emit(
                None,
                DaemonEvent::BrowserStateChanged {
                    active: status.active,
                    url: status.url.clone(),
                    title: status.title.clone(),
                    paused_by_user: status.paused_by_user,
                    headless: status.headless,
                    console_error_count: status.console_error_count,
                    network_error_count: status.network_error_count,
                },
            )
            .await;
    }

    pub(super) async fn set_action_label(&self, label: Option<String>) {
        let mut guard = self.inner.state.lock().await;
        guard.action_label = label;
    }

    pub(super) async fn refresh_page_meta(&self, cdp: &CdpClient) -> (String, String) {
        let meta = eval_js_value(
            cdp,
            "({ url: location.href || '', title: document.title || '' })",
            false,
        )
        .await
        .unwrap_or(Value::Null);

        let url = meta
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let title = meta
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        let mut guard = self.inner.state.lock().await;
        if !url.is_empty() {
            guard.url = url.clone();
        }
        guard.title = title.clone();
        (guard.url.clone(), guard.title.clone())
    }

    pub(super) async fn collect_recent_errors(
        &self,
    ) -> (Vec<BrowserConsoleEntry>, Vec<BrowserNetworkError>) {
        let guard = self.inner.state.lock().await;
        let console_errors = guard
            .console_entries
            .iter()
            .filter(|e| matches!(e.level.as_str(), "error" | "assert"))
            .rev()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let network_errors = guard
            .network_errors
            .iter()
            .rev()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        (console_errors, network_errors)
    }
}

pub(super) fn build_status(state: &BrowserRuntimeState, paused_by_user: bool) -> BrowserStatus {
    let console_error_count = state
        .console_entries
        .iter()
        .filter(|e| matches!(e.level.as_str(), "error" | "assert"))
        .count();
    BrowserStatus {
        active: state.active,
        url: state.url.clone(),
        title: state.title.clone(),
        paused_by_user,
        headless: state.headless,
        console_error_count,
        network_error_count: state.network_errors.len(),
        viewport_width: state.viewport_width,
        viewport_height: state.viewport_height,
        binary_path: state.binary_path.clone(),
    }
}
