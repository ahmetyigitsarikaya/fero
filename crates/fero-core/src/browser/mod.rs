//! Sandboxed Chromium (CDP) browser manager with live JPEG screencast,
//! soft glowing blue AI cursor animations, console/network diagnostics,
//! and interactive user pause/takeover controls.

pub mod cdp;
pub mod cursor;
pub mod provider;

use std::collections::{HashMap, VecDeque};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use fero_protocol::DaemonEvent;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{mpsc, watch, Mutex};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::bus::EventBus;
use crate::error::{CoreError, Result};
use crate::process_util::{
    assign_child_to_job, configure_hidden_tokio_command, kill_process_tree, WindowsJobObject,
};

use self::cdp::{parse_key_combo, CdpClient, CdpEvent};
use self::cursor::{AI_CURSOR_INIT_SCRIPT, STEALTH_INIT_SCRIPT};

const DEFAULT_VIEWPORT_WIDTH: u32 = 1280;
const DEFAULT_VIEWPORT_HEIGHT: u32 = 800;
const MAX_CONSOLE_ENTRIES: usize = 200;
const MAX_NETWORK_ERRORS: usize = 200;
const FRAME_THROTTLE_MS: u64 = 120;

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

struct BrowserRuntimeState {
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

struct BrowserManagerInner {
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

    /// Launch the isolated Chromium sandbox (or reuse it if already active with matching mode)
    /// and optionally navigate to `url`.
    pub async fn open(&self, url: Option<&str>, headless: bool) -> Result<BrowserStatus> {
        let already_matching = {
            let guard = self.inner.state.lock().await;
            guard.active && guard.cdp.is_some() && guard.headless == headless
        };

        if already_matching {
            if let Some(target_url) = url.filter(|u| !u.trim().is_empty()) {
                let _ = self.navigate(target_url).await?;
            }
            return Ok(self.status().await);
        }

        // If an instance is running in a different headless/headed mode, close it cleanly first.
        let needs_close = {
            let guard = self.inner.state.lock().await;
            guard.active || guard.child.is_some() || guard.cdp.is_some()
        };
        if needs_close {
            let _ = self.close().await;
        }

        let binary_path = discover_chromium_binary().ok_or_else(|| {
            CoreError::Config(
                "No Chromium-based browser found. Install Chrome/Edge/Brave/Chromium or set FERO_BROWSER_PATH."
                    .to_string(),
            )
        })?;

        let port = find_free_loopback_port()?;
        let profile_dir =
            std::env::temp_dir().join(format!("fero-browser-sandbox-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&profile_dir)?;

        let mut cmd = tokio::process::Command::new(&binary_path);
        if headless {
            configure_hidden_tokio_command(&mut cmd);
            cmd.arg("--headless=new");
        }
        cmd.args([
            format!("--user-data-dir={}", profile_dir.display()),
            format!("--remote-debugging-port={port}"),
            format!(
                "--window-size={},{}",
                DEFAULT_VIEWPORT_WIDTH, DEFAULT_VIEWPORT_HEIGHT
            ),
            "--no-first-run".to_string(),
            "--no-default-browser-check".to_string(),
            "--disable-blink-features=AutomationControlled".to_string(),
            "--disable-background-networking".to_string(),
            "--disable-sync".to_string(),
            "--metrics-recording-only".to_string(),
            "about:blank".to_string(),
        ]);
        cmd.stdout(std::process::Stdio::null());
        cmd.stderr(std::process::Stdio::null());

        let child = cmd.spawn().map_err(|err| {
            let _ = std::fs::remove_dir_all(&profile_dir);
            CoreError::SandboxFailed(format!(
                "failed to launch Chromium '{}': {err}",
                binary_path.display()
            ))
        })?;

        let child_pid = child.id();
        let job = assign_child_to_job(&child);

        let ws_url = match poll_page_websocket_url(port).await {
            Ok(url) => url,
            Err(err) => {
                if let Some(pid) = child_pid {
                    kill_process_tree(pid).await;
                }
                drop(job);
                let _ = std::fs::remove_dir_all(&profile_dir);
                return Err(err);
            }
        };

        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let cdp = match CdpClient::connect(&ws_url, event_tx).await {
            Ok(client) => client,
            Err(err) => {
                if let Some(pid) = child_pid {
                    kill_process_tree(pid).await;
                }
                drop(job);
                let _ = std::fs::remove_dir_all(&profile_dir);
                return Err(err);
            }
        };

        // Enable core CDP domains.
        let _ = cdp.call("Page.enable", json!({})).await;
        let _ = cdp.call("Runtime.enable", json!({})).await;
        let _ = cdp.call("Network.enable", json!({})).await;
        let _ = cdp.call("DOM.enable", json!({})).await;
        let _ = cdp.call("Log.enable", json!({})).await;

        // Build a realistic human User-Agent by stripping `HeadlessChrome/`.
        if let Ok(version_info) = cdp.call("Browser.getVersion", json!({})).await {
            if let Some(ua) = version_info.get("userAgent").and_then(Value::as_str) {
                let human_ua = ua.replace("HeadlessChrome/", "Chrome/");
                let _ = cdp
                    .call(
                        "Network.setUserAgentOverride",
                        json!({
                            "userAgent": human_ua,
                            "acceptLanguage": "tr-TR,tr;q=0.9,en-US;q=0.8,en;q=0.7"
                        }),
                    )
                    .await;
            }
        }

        // Register stealth + AI cursor overlay scripts on every new document.
        let _ = cdp
            .call(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": STEALTH_INIT_SCRIPT }),
            )
            .await;
        let _ = cdp
            .call(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": AI_CURSOR_INIT_SCRIPT }),
            )
            .await;
        let _ = eval_script_ignore_result(&cdp, STEALTH_INIT_SCRIPT).await;
        let _ = eval_script_ignore_result(&cdp, AI_CURSOR_INIT_SCRIPT).await;

        // Start live JPEG screencast.
        let _ = cdp
            .call(
                "Page.startScreencast",
                json!({
                    "format": "jpeg",
                    "quality": 68,
                    "maxWidth": DEFAULT_VIEWPORT_WIDTH,
                    "maxHeight": DEFAULT_VIEWPORT_HEIGHT,
                    "everyNthFrame": 2
                }),
            )
            .await;

        let event_task = self.spawn_event_loop(cdp.clone(), event_rx);
        let _ = self.inner.paused_tx.send(false);

        {
            let mut guard = self.inner.state.lock().await;
            guard.active = true;
            guard.headless = headless;
            guard.url = "about:blank".to_string();
            guard.title = String::new();
            guard.viewport_width = DEFAULT_VIEWPORT_WIDTH;
            guard.viewport_height = DEFAULT_VIEWPORT_HEIGHT;
            guard.cursor_x = 64.0;
            guard.cursor_y = 64.0;
            guard.action_label = None;
            guard.binary_path = Some(binary_path.display().to_string());
            guard.profile_dir = Some(profile_dir);
            guard.child = Some(child);
            guard.child_pid = child_pid;
            guard.job = job;
            guard.cdp = Some(cdp);
            guard.event_task = Some(event_task);
            guard.console_entries.clear();
            guard.network_errors.clear();
            guard.element_coords.clear();
        }

        if let Some(target_url) = url.filter(|u| !u.trim().is_empty()) {
            let _ = self.navigate(target_url).await?;
        }

        let status = self.status().await;
        self.emit_state_changed(&status).await;
        Ok(status)
    }

    /// Navigate the active page to `url`, wait for load, re-inject the AI cursor,
    /// and return page metadata plus recent console/network errors.
    pub async fn navigate(&self, url: &str) -> Result<Value> {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidParams("url cannot be empty".to_string()));
        }

        self.wait_if_paused().await?;
        let cdp = self.ensure_cdp().await?;

        self.set_action_label(Some("Yükleniyor".to_string())).await;
        let nav_res = cdp.call("Page.navigate", json!({ "url": trimmed })).await?;
        if let Some(err_text) = nav_res.get("errorText").and_then(Value::as_str) {
            return Err(CoreError::SandboxFailed(format!(
                "navigation to '{trimmed}' failed: {err_text}"
            )));
        }

        wait_for_document_ready(&cdp, Duration::from_secs(10)).await;
        let _ = eval_script_ignore_result(&cdp, STEALTH_INIT_SCRIPT).await;
        let _ = eval_script_ignore_result(&cdp, AI_CURSOR_INIT_SCRIPT).await;
        self.set_action_label(None).await;

        let (current_url, title) = self.refresh_page_meta(&cdp).await;
        let (console_errors, network_errors) = self.collect_recent_errors().await;

        let status = self.status().await;
        self.emit_state_changed(&status).await;

        Ok(json!({
            "url": current_url,
            "title": title,
            "console_errors": console_errors,
            "network_errors": network_errors,
        }))
    }

    /// Inspect visible interactive DOM elements, store their coordinates for `browser_click`
    /// and `browser_type`, and return structured elements, page text excerpt, and errors.
    pub async fn snapshot(&self, max_elements: usize) -> Result<Value> {
        let limit = max_elements.clamp(1, 300);
        self.wait_if_paused().await?;
        let cdp = self.ensure_cdp().await?;

        let expr = format!(
            r#"(() => {{
  const MAX = {limit};
  const selectors = [
    'a[href]',
    'button',
    'input:not([type="hidden"])',
    'textarea',
    'select',
    '[role="button"]',
    '[role="link"]',
    '[role="textbox"]',
    '[role="tab"]',
    '[role="menuitem"]',
    '[role="checkbox"]',
    '[role="switch"]',
    '[contenteditable="true"]',
    '[tabindex]:not([tabindex="-1"])'
  ].join(',');

  const vw = window.innerWidth || 1280;
  const vh = window.innerHeight || 800;
  const seen = new Set();
  const elements = [];
  let nextId = 1;

  for (const el of document.querySelectorAll(selectors)) {{
    if (elements.length >= MAX) break;
    if (seen.has(el)) continue;
    seen.add(el);
    if (el.id === '__fero_ai_cursor_host') continue;
    const style = window.getComputedStyle(el);
    if (style.display === 'none' || style.visibility === 'hidden' || parseFloat(style.opacity || '1') <= 0.02) {{
      continue;
    }}
    const rect = el.getBoundingClientRect();
    if (rect.width < 4 || rect.height < 4) continue;
    if (rect.bottom < 0 || rect.right < 0 || rect.top > vh || rect.left > vw) continue;

    const tag = (el.tagName || '').toLowerCase();
    const role = el.getAttribute('role') || '';
    const aria = el.getAttribute('aria-label') || '';
    const placeholder = el.getAttribute('placeholder') || '';
    const href = el.getAttribute('href') || '';
    const inputType = el.getAttribute('type') || '';
    const text = (el.innerText || el.value || '').replace(/\s+/g, ' ').trim().slice(0, 120);
    const label = (aria || text || placeholder || el.getAttribute('title') || tag).slice(0, 120);

    elements.push({{
      id: nextId++,
      tag,
      role,
      type: inputType,
      text,
      placeholder,
      aria_label: aria,
      label,
      href: href.slice(0, 240),
      x: Math.round((rect.left + rect.width * 0.5) * 10) / 10,
      y: Math.round((rect.top + rect.height * 0.5) * 10) / 10,
      bbox: {{
        x: Math.round(rect.left),
        y: Math.round(rect.top),
        width: Math.round(rect.width),
        height: Math.round(rect.height)
      }}
    }});
  }}

  const bodyText = (document.body ? (document.body.innerText || '') : '')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, 4000);

  return {{
    url: location.href,
    title: document.title || '',
    viewport: {{ width: vw, height: vh }},
    elements,
    text_excerpt: bodyText
  }};
}})()"#
        );

        let val = eval_js_value(&cdp, &expr, false).await?;

        let mut coords: HashMap<usize, (f64, f64, String)> = HashMap::new();
        if let Some(arr) = val.get("elements").and_then(Value::as_array) {
            for item in arr {
                let Some(id) = item.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                let Some(x) = item.get("x").and_then(Value::as_f64) else {
                    continue;
                };
                let Some(y) = item.get("y").and_then(Value::as_f64) else {
                    continue;
                };
                let label = item
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("öğe")
                    .to_string();
                coords.insert(id as usize, (x, y, label));
            }
        }

        let url = val
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let title = val
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        {
            let mut guard = self.inner.state.lock().await;
            guard.element_coords = coords;
            if !url.is_empty() {
                guard.url = url.clone();
            }
            guard.title = title.clone();
        }

        let (console_errors, network_errors) = self.collect_recent_errors().await;

        Ok(json!({
            "url": url,
            "title": title,
            "viewport": val.get("viewport").cloned().unwrap_or(json!({
                "width": DEFAULT_VIEWPORT_WIDTH,
                "height": DEFAULT_VIEWPORT_HEIGHT
            })),
            "elements": val.get("elements").cloned().unwrap_or(json!([])),
            "text_excerpt": val.get("text_excerpt").cloned().unwrap_or(json!("")),
            "console_errors": console_errors,
            "network_errors": network_errors,
        }))
    }

    /// Glide the glowing blue AI cursor to a target element or coordinate and click it.
    pub async fn click(
        &self,
        element_id: Option<usize>,
        selector: Option<&str>,
        x: Option<f64>,
        y: Option<f64>,
        button: &str,
        click_count: i32,
    ) -> Result<Value> {
        self.wait_if_paused().await?;
        let cdp = self.ensure_cdp().await?;

        let (tx, ty, label) = self
            .resolve_target(&cdp, element_id, selector, x, y)
            .await?;
        let action_label = if label.is_empty() {
            "Tıklanıyor".to_string()
        } else {
            format!("Tıklanıyor: {}", truncate_chars(&label, 28))
        };

        self.animate_cursor_click(&cdp, tx, ty, &action_label).await;

        let cdp_button = normalize_mouse_button(button);
        let clicks = click_count.clamp(1, 3);
        let buttons_mask = match cdp_button {
            "right" => 2,
            "middle" => 4,
            _ => 1,
        };

        let _ = cdp
            .call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseMoved",
                    "x": tx,
                    "y": ty,
                    "button": "none",
                    "buttons": 0,
                }),
            )
            .await;

        for step in 1..=clicks {
            let _ = cdp
                .call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mousePressed",
                        "x": tx,
                        "y": ty,
                        "button": cdp_button,
                        "buttons": buttons_mask,
                        "clickCount": step,
                    }),
                )
                .await?;
            let _ = cdp
                .call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseReleased",
                        "x": tx,
                        "y": ty,
                        "button": cdp_button,
                        "buttons": 0,
                        "clickCount": step,
                    }),
                )
                .await?;
        }

        tokio::time::sleep(Duration::from_millis(250)).await;
        let _ = eval_script_ignore_result(&cdp, AI_CURSOR_INIT_SCRIPT).await;
        let (url, title) = self.refresh_page_meta(&cdp).await;
        let (console_errors, network_errors) = self.collect_recent_errors().await;

        let status = self.status().await;
        self.emit_state_changed(&status).await;

        Ok(json!({
            "clicked": { "x": tx, "y": ty, "button": cdp_button, "click_count": clicks },
            "url": url,
            "title": title,
            "console_errors": console_errors,
            "network_errors": network_errors,
        }))
    }

    /// Focus an optional target element, optionally clear existing text, type text via
    /// `Input.insertText`, and optionally press Enter.
    pub async fn type_text(
        &self,
        element_id: Option<usize>,
        selector: Option<&str>,
        text: &str,
        clear_first: bool,
        press_enter: bool,
    ) -> Result<Value> {
        self.wait_if_paused().await?;
        let cdp = self.ensure_cdp().await?;

        if element_id.is_some() || selector.is_some() {
            let (tx, ty, label) = self
                .resolve_target(&cdp, element_id, selector, None, None)
                .await?;
            let action_label = if label.is_empty() {
                "Yazılıyor".to_string()
            } else {
                format!("Yazılıyor: {}", truncate_chars(&label, 24))
            };
            self.animate_cursor_click(&cdp, tx, ty, &action_label).await;

            let _ = cdp
                .call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseMoved",
                        "x": tx,
                        "y": ty,
                        "button": "none",
                    }),
                )
                .await;
            let _ = cdp
                .call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mousePressed",
                        "x": tx,
                        "y": ty,
                        "button": "left",
                        "buttons": 1,
                        "clickCount": 1,
                    }),
                )
                .await?;
            let _ = cdp
                .call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseReleased",
                        "x": tx,
                        "y": ty,
                        "button": "left",
                        "buttons": 0,
                        "clickCount": 1,
                    }),
                )
                .await?;
            tokio::time::sleep(Duration::from_millis(80)).await;
        } else {
            self.show_cursor_hint(&cdp, "Yazılıyor").await;
        }

        if clear_first {
            let select_all = if cfg!(target_os = "macos") {
                "Meta+A"
            } else {
                "Control+A"
            };
            dispatch_key_combo(&cdp, select_all).await?;
            dispatch_key_combo(&cdp, "Backspace").await?;
        }

        if !text.is_empty() {
            cdp.call("Input.insertText", json!({ "text": text }))
                .await?;
        }

        if press_enter {
            dispatch_key_combo(&cdp, "Enter").await?;
            tokio::time::sleep(Duration::from_millis(220)).await;
        }

        let (url, title) = self.refresh_page_meta(&cdp).await;
        Ok(json!({
            "typed_chars": text.chars().count(),
            "cleared_first": clear_first,
            "pressed_enter": press_enter,
            "url": url,
            "title": title,
        }))
    }

    /// Press a single key or modifier shortcut combo (e.g. `"Enter"`, `"Control+Shift+R"`).
    pub async fn press_key(&self, combo: &str) -> Result<Value> {
        let trimmed = combo.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidParams(
                "key combo cannot be empty".to_string(),
            ));
        }
        self.wait_if_paused().await?;
        let cdp = self.ensure_cdp().await?;

        self.show_cursor_hint(&cdp, trimmed).await;
        dispatch_key_combo(&cdp, trimmed).await?;
        tokio::time::sleep(Duration::from_millis(120)).await;

        let (url, title) = self.refresh_page_meta(&cdp).await;
        Ok(json!({
            "combo": trimmed,
            "url": url,
            "title": title,
        }))
    }

    /// Scroll the page or a targeted scrollable element smoothly.
    pub async fn scroll(
        &self,
        delta_x: f64,
        delta_y: f64,
        selector: Option<&str>,
    ) -> Result<Value> {
        self.wait_if_paused().await?;
        let cdp = self.ensure_cdp().await?;

        let (tx, ty) = if let Some(sel) = selector.filter(|s| !s.trim().is_empty()) {
            let (cx, cy, _) = self
                .resolve_target(&cdp, None, Some(sel), None, None)
                .await?;
            (cx, cy)
        } else {
            let guard = self.inner.state.lock().await;
            (
                guard.viewport_width as f64 * 0.5,
                guard.viewport_height as f64 * 0.5,
            )
        };

        self.show_cursor_hint(&cdp, "Kaydırılıyor").await;

        cdp.call(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseWheel",
                "x": tx,
                "y": ty,
                "deltaX": delta_x,
                "deltaY": delta_y,
            }),
        )
        .await?;

        tokio::time::sleep(Duration::from_millis(150)).await;
        let scroll_pos = eval_js_value(
            &cdp,
            "({ scrollX: Math.round(window.scrollX), scrollY: Math.round(window.scrollY) })",
            false,
        )
        .await
        .unwrap_or(json!({ "scrollX": 0, "scrollY": 0 }));

        Ok(json!({
            "delta_x": delta_x,
            "delta_y": delta_y,
            "scroll": scroll_pos,
        }))
    }

    /// Capture a PNG screenshot and persist it under `<workspace>/.fero/state/screenshots/`.
    pub async fn screenshot(&self, full_page: bool) -> Result<Value> {
        self.wait_if_paused().await?;
        let cdp = self.ensure_cdp().await?;

        let res = cdp
            .call(
                "Page.captureScreenshot",
                json!({
                    "format": "png",
                    "captureBeyondViewport": full_page,
                }),
            )
            .await?;

        let b64 = res
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| CoreError::SandboxFailed("CDP screenshot returned no data".into()))?;
        let png_bytes = decode_base64(b64)?;

        let dir = self
            .inner
            .workspace_root
            .join(".fero")
            .join("state")
            .join("screenshots");
        std::fs::create_dir_all(&dir)?;

        let timestamp = Utc::now().format("%Y%m%d-%H%M%S-%3f");
        let file_path = dir.join(format!("browser-{timestamp}.png"));
        std::fs::write(&file_path, &png_bytes)?;

        let (url, title) = self.refresh_page_meta(&cdp).await;
        Ok(json!({
            "path": file_path.display().to_string(),
            "bytes": png_bytes.len(),
            "url": url,
            "title": title,
            "image_base64": b64,
            "mime_type": "image/png",
        }))
    }

    /// Resize the emulated browser viewport, restart the screencast at the new
    /// dimensions, and emit `BrowserStateChanged`.
    pub async fn set_viewport(
        &self,
        width: u32,
        height: u32,
        mobile: bool,
    ) -> Result<BrowserStatus> {
        if width == 0 || height == 0 {
            return Err(CoreError::InvalidParams(
                "viewport width and height must be greater than 0".to_string(),
            ));
        }
        let clamped_w = width.clamp(240, 3840);
        let clamped_h = height.clamp(240, 2160);
        let cdp = self.ensure_cdp().await?;

        cdp.call(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": clamped_w,
                "height": clamped_h,
                "deviceScaleFactor": if mobile { 2 } else { 1 },
                "mobile": mobile,
            }),
        )
        .await?;

        {
            let mut guard = self.inner.state.lock().await;
            guard.viewport_width = clamped_w;
            guard.viewport_height = clamped_h;
            guard.element_coords.clear();
        }

        let _ = cdp.call("Page.stopScreencast", json!({})).await;
        let _ = cdp
            .call(
                "Page.startScreencast",
                json!({
                    "format": "jpeg",
                    "quality": 68,
                    "maxWidth": clamped_w,
                    "maxHeight": clamped_h,
                    "everyNthFrame": 2
                }),
            )
            .await;

        let status = self.status().await;
        self.emit_state_changed(&status).await;
        Ok(status)
    }

    /// Inspect the DOM element at viewport coordinates `(x, y)` (bypasses pause gate
    /// for interactive GUI element picking) and flash a soft `#3b82f6` highlight outline.
    pub async fn pick_element_at(&self, x: f64, y: f64) -> Result<Value> {
        let cdp = self.ensure_cdp().await?;

        let expr = format!(
            r#"(() => {{
  const px = {x};
  const py = {y};
  const cursorHost = document.getElementById('__fero_ai_cursor_host');
  const prevDisplay = cursorHost ? cursorHost.style.display : null;
  let el = null;
  try {{
    if (cursorHost) cursorHost.style.display = 'none';
    el = document.elementFromPoint(px, py);
  }} finally {{
    if (cursorHost) cursorHost.style.display = prevDisplay || '';
  }}

  if (!el || el.nodeType !== 1) {{
    return {{
      found: false,
      selector: '',
      tag: '',
      id: '',
      classes: [],
      text: '',
      aria_label: '',
      rect: {{ x: 0, y: 0, width: 0, height: 0 }},
      outer_html_excerpt: ''
    }};
  }}

  const escapeIdent = (s) => {{
    if (typeof CSS !== 'undefined' && typeof CSS.escape === 'function') {{
      return CSS.escape(s);
    }}
    return String(s).replace(/([^a-zA-Z0-9_-])/g, '\\$1');
  }};

  const isUnique = (sel) => {{
    try {{
      return document.querySelectorAll(sel).length === 1;
    }} catch (_) {{
      return false;
    }}
  }};

  const buildSelector = (target) => {{
    if (target.id) {{
      const idSel = '#' + escapeIdent(target.id);
      if (isUnique(idSel)) return idSel;
    }}

    const parts = [];
    let cur = target;
    let depth = 0;
    while (cur && cur.nodeType === 1 && depth < 6) {{
      const tag = (cur.tagName || '').toLowerCase();
      if (!tag) break;

      if (cur.id) {{
        const idSel = '#' + escapeIdent(cur.id);
        if (isUnique(idSel)) {{
          parts.unshift(idSel);
          break;
        }}
      }}

      let seg = tag;
      const cls = Array.from(cur.classList || [])
        .filter((c) => c && c.length <= 40 && !/^(active|focus|hover|open|selected)$/i.test(c))
        .slice(0, 2);
      if (cls.length > 0) {{
        seg += '.' + cls.map(escapeIdent).join('.');
      }}

      const parent = cur.parentElement;
      if (parent) {{
        const sameTag = Array.from(parent.children).filter(
          (ch) => (ch.tagName || '').toLowerCase() === tag
        );
        if (sameTag.length > 1) {{
          const idx = sameTag.indexOf(cur) + 1;
          if (idx > 0) seg += ':nth-of-type(' + idx + ')';
        }}
      }}

      parts.unshift(seg);
      const candidate = parts.join(' > ');
      if (isUnique(candidate)) return candidate;
      if (tag === 'body' || tag === 'html') break;
      cur = parent;
      depth += 1;
    }}
    return parts.join(' > ');
  }};

  const rect = el.getBoundingClientRect();
  const selector = buildSelector(el);
  const tag = (el.tagName || '').toLowerCase();
  const id = el.id || '';
  const classes = Array.from(el.classList || []).slice(0, 12);
  const text = (el.innerText || el.textContent || el.value || '')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, 200);
  const ariaLabel = el.getAttribute('aria-label') || '';
  const outerHtmlExcerpt = (el.outerHTML || '')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, 400);

  try {{
    const prevOverlay = document.getElementById('__fero_pick_highlight');
    if (prevOverlay) prevOverlay.remove();
    const overlay = document.createElement('div');
    overlay.id = '__fero_pick_highlight';
    overlay.style.cssText = [
      'position:fixed',
      'left:' + Math.round(rect.left) + 'px',
      'top:' + Math.round(rect.top) + 'px',
      'width:' + Math.max(2, Math.round(rect.width)) + 'px',
      'height:' + Math.max(2, Math.round(rect.height)) + 'px',
      'pointer-events:none',
      'z-index:2147483646',
      'box-sizing:border-box',
      'border:2px solid #3b82f6',
      'background:rgba(59,130,246,0.14)',
      'border-radius:4px',
      'box-shadow:0 0 0 4px rgba(59,130,246,0.24)',
      'opacity:1',
      'transition:opacity 250ms ease'
    ].join(';');
    (document.documentElement || document.body).appendChild(overlay);
    setTimeout(() => {{ overlay.style.opacity = '0'; }}, 650);
    setTimeout(() => {{ if (overlay.parentNode) overlay.remove(); }}, 900);
  }} catch (_) {{}}

  return {{
    found: true,
    selector,
    tag,
    id,
    classes,
    text,
    aria_label: ariaLabel,
    rect: {{
      x: Math.round(rect.left * 10) / 10,
      y: Math.round(rect.top * 10) / 10,
      width: Math.round(rect.width * 10) / 10,
      height: Math.round(rect.height * 10) / 10
    }},
    outer_html_excerpt: outerHtmlExcerpt
  }};
}})()"#
        );

        eval_js_value(&cdp, &expr, false).await
    }

    /// Return buffered console messages and network errors, optionally clearing them.
    pub async fn console_and_network(&self, clear: bool) -> Result<Value> {
        let (console_entries, network_errors) = {
            let mut guard = self.inner.state.lock().await;
            let console: Vec<BrowserConsoleEntry> = guard.console_entries.iter().cloned().collect();
            let network: Vec<BrowserNetworkError> = guard.network_errors.iter().cloned().collect();
            if clear {
                guard.console_entries.clear();
                guard.network_errors.clear();
            }
            (console, network)
        };

        if clear {
            let status = self.status().await;
            self.emit_state_changed(&status).await;
        }

        Ok(json!({
            "console": console_entries,
            "network_errors": network_errors,
        }))
    }

    /// Evaluate an arbitrary JavaScript expression in the active page context.
    pub async fn eval_js(&self, expression: &str) -> Result<Value> {
        self.wait_if_paused().await?;
        let cdp = self.ensure_cdp().await?;
        eval_js_value(&cdp, expression, true).await
    }

    /// Forward direct user mouse input during interactive takeover (bypasses pause gate).
    pub async fn user_mouse_input(
        &self,
        kind: &str,
        x: f64,
        y: f64,
        button: &str,
        delta_y: f64,
    ) -> Result<()> {
        let cdp = self.ensure_cdp().await?;
        let cdp_button = normalize_mouse_button(button);

        match kind {
            "move" | "mouseMoved" => {
                cdp.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseMoved",
                        "x": x,
                        "y": y,
                        "button": "none",
                    }),
                )
                .await?;
            }
            "down" | "mousePressed" => {
                let buttons = match cdp_button {
                    "right" => 2,
                    "middle" => 4,
                    _ => 1,
                };
                cdp.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mousePressed",
                        "x": x,
                        "y": y,
                        "button": cdp_button,
                        "buttons": buttons,
                        "clickCount": 1,
                    }),
                )
                .await?;
            }
            "up" | "mouseReleased" => {
                cdp.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseReleased",
                        "x": x,
                        "y": y,
                        "button": cdp_button,
                        "buttons": 0,
                        "clickCount": 1,
                    }),
                )
                .await?;
            }
            "click" => {
                let buttons = match cdp_button {
                    "right" => 2,
                    "middle" => 4,
                    _ => 1,
                };
                cdp.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseMoved",
                        "x": x,
                        "y": y,
                        "button": "none",
                    }),
                )
                .await?;
                cdp.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mousePressed",
                        "x": x,
                        "y": y,
                        "button": cdp_button,
                        "buttons": buttons,
                        "clickCount": 1,
                    }),
                )
                .await?;
                cdp.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseReleased",
                        "x": x,
                        "y": y,
                        "button": cdp_button,
                        "buttons": 0,
                        "clickCount": 1,
                    }),
                )
                .await?;
            }
            "wheel" | "mouseWheel" => {
                cdp.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseWheel",
                        "x": x,
                        "y": y,
                        "deltaX": 0.0,
                        "deltaY": delta_y,
                    }),
                )
                .await?;
            }
            other => {
                return Err(CoreError::InvalidParams(format!(
                    "unsupported user mouse input kind '{other}'"
                )));
            }
        }

        {
            let mut guard = self.inner.state.lock().await;
            guard.cursor_x = x;
            guard.cursor_y = y;
        }
        Ok(())
    }

    /// Forward direct user keyboard input during interactive takeover (bypasses pause gate).
    pub async fn user_key_input(
        &self,
        kind: &str,
        key: Option<&str>,
        text: Option<&str>,
        combo: Option<&str>,
    ) -> Result<()> {
        let cdp = self.ensure_cdp().await?;

        if let Some(c) = combo.filter(|s| !s.trim().is_empty()) {
            return dispatch_key_combo(&cdp, c).await;
        }

        match kind {
            "text" | "insert" => {
                if let Some(t) = text.filter(|s| !s.is_empty()) {
                    cdp.call("Input.insertText", json!({ "text": t })).await?;
                }
            }
            "press" => {
                if let Some(k) = key.filter(|s| !s.trim().is_empty()) {
                    dispatch_key_combo(&cdp, k).await?;
                } else if let Some(t) = text.filter(|s| !s.is_empty()) {
                    cdp.call("Input.insertText", json!({ "text": t })).await?;
                }
            }
            "down" | "keyDown" => {
                if let Some(k) = key.filter(|s| !s.trim().is_empty()) {
                    let spec = parse_key_combo(k);
                    let mut payload = json!({
                        "type": "rawKeyDown",
                        "modifiers": spec.modifiers,
                        "key": spec.key,
                        "code": spec.code,
                        "windowsVirtualKeyCode": spec.windows_vk,
                        "nativeVirtualKeyCode": spec.windows_vk,
                    });
                    if let Some(txt) = text.map(ToString::to_string).or(spec.text) {
                        payload["text"] = json!(txt);
                        payload["unmodifiedText"] = json!(txt);
                    }
                    cdp.call("Input.dispatchKeyEvent", payload).await?;
                }
            }
            "up" | "keyUp" => {
                if let Some(k) = key.filter(|s| !s.trim().is_empty()) {
                    let spec = parse_key_combo(k);
                    cdp.call(
                        "Input.dispatchKeyEvent",
                        json!({
                            "type": "keyUp",
                            "modifiers": spec.modifiers,
                            "key": spec.key,
                            "code": spec.code,
                            "windowsVirtualKeyCode": spec.windows_vk,
                            "nativeVirtualKeyCode": spec.windows_vk,
                        }),
                    )
                    .await?;
                }
            }
            other => {
                return Err(CoreError::InvalidParams(format!(
                    "unsupported user key input kind '{other}'"
                )));
            }
        }
        Ok(())
    }

    /// Close the sandboxed Chromium instance, clean up its temporary profile directory,
    /// and emit `BrowserStateChanged { active: false, ... }`.
    pub async fn close(&self) -> Result<BrowserStatus> {
        let (cdp, event_task, mut child, child_pid, job, profile_dir) = {
            let mut guard = self.inner.state.lock().await;
            guard.active = false;
            guard.url.clear();
            guard.title.clear();
            guard.action_label = None;
            guard.element_coords.clear();
            (
                guard.cdp.take(),
                guard.event_task.take(),
                guard.child.take(),
                guard.child_pid.take(),
                guard.job.take(),
                guard.profile_dir.take(),
            )
        };

        // Wake any AI action currently blocked on the pause gate.
        let _ = self.inner.paused_tx.send(false);

        if let Some(client) = cdp {
            let _ = tokio::time::timeout(
                Duration::from_millis(800),
                client.call("Browser.close", json!({})),
            )
            .await;
            client.close();
        }

        if let Some(handle) = event_task {
            handle.abort();
        }

        if let Some(ref mut ch) = child {
            let _ = ch.kill().await;
            let _ = tokio::time::timeout(Duration::from_secs(2), ch.wait()).await;
        }
        if let Some(pid) = child_pid {
            kill_process_tree(pid).await;
        }
        drop(job);

        if let Some(dir) = profile_dir {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let _ = std::fs::remove_dir_all(&dir);
        }

        let status = self.status().await;
        self.emit_state_changed(&status).await;
        Ok(status)
    }

    fn spawn_event_loop(
        &self,
        cdp: CdpClient,
        mut event_rx: mpsc::UnboundedReceiver<CdpEvent>,
    ) -> JoinHandle<()> {
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let mut last_frame_sent = Instant::now()
                .checked_sub(Duration::from_millis(FRAME_THROTTLE_MS))
                .unwrap_or_else(Instant::now);

            while let Some(ev) = event_rx.recv().await {
                match ev {
                    CdpEvent::ScreencastFrame {
                        data,
                        session_id,
                        width,
                        height,
                    } => {
                        let _ = cdp
                            .call(
                                "Page.screencastFrameAck",
                                json!({ "sessionId": session_id }),
                            )
                            .await;

                        if last_frame_sent.elapsed() < Duration::from_millis(FRAME_THROTTLE_MS) {
                            continue;
                        }
                        last_frame_sent = Instant::now();

                        let (url, title, cursor_x, cursor_y, action_label) = {
                            let mut guard = inner.state.lock().await;
                            guard.viewport_width = width;
                            guard.viewport_height = height;
                            (
                                guard.url.clone(),
                                guard.title.clone(),
                                guard.cursor_x,
                                guard.cursor_y,
                                guard.action_label.clone(),
                            )
                        };

                        inner
                            .bus
                            .broadcast_live(
                                None,
                                DaemonEvent::BrowserFrame {
                                    jpeg_base64: data,
                                    url,
                                    title,
                                    width,
                                    height,
                                    cursor_x,
                                    cursor_y,
                                    action_label,
                                },
                            )
                            .await;
                    }
                    CdpEvent::ConsoleMessage {
                        level,
                        text,
                        source,
                        timestamp_ms,
                    } => {
                        {
                            let mut guard = inner.state.lock().await;
                            if guard.console_entries.len() >= MAX_CONSOLE_ENTRIES {
                                guard.console_entries.pop_front();
                            }
                            guard.console_entries.push_back(BrowserConsoleEntry {
                                level: level.clone(),
                                text: text.clone(),
                                source: source.clone(),
                                timestamp_ms,
                            });
                        }
                        let _ = inner
                            .bus
                            .emit(
                                None,
                                DaemonEvent::BrowserConsoleEvent {
                                    level,
                                    text,
                                    source,
                                    timestamp_ms,
                                },
                            )
                            .await;
                    }
                    CdpEvent::NetworkError {
                        url,
                        status,
                        error_text,
                        timestamp_ms,
                    } => {
                        let mut guard = inner.state.lock().await;
                        if guard.network_errors.len() >= MAX_NETWORK_ERRORS {
                            guard.network_errors.pop_front();
                        }
                        guard.network_errors.push_back(BrowserNetworkError {
                            url,
                            status,
                            error_text,
                            timestamp_ms,
                        });
                    }
                    CdpEvent::NetworkActivity {
                        method,
                        url,
                        status,
                        failed,
                        error_text,
                        timestamp_ms,
                    } => {
                        if failed || status.is_some_and(|s| s >= 400) {
                            let mut guard = inner.state.lock().await;
                            if guard.network_errors.len() >= MAX_NETWORK_ERRORS {
                                guard.network_errors.pop_front();
                            }
                            guard.network_errors.push_back(BrowserNetworkError {
                                url: url.clone(),
                                status,
                                error_text: error_text.clone().unwrap_or_else(|| {
                                    status
                                        .map(|s| format!("HTTP {s}"))
                                        .unwrap_or_else(|| "Network loading failed".to_string())
                                }),
                                timestamp_ms,
                            });
                        }
                        inner
                            .bus
                            .broadcast_live(
                                None,
                                DaemonEvent::BrowserNetworkEvent {
                                    method,
                                    url,
                                    status,
                                    failed,
                                    error_text,
                                    timestamp_ms,
                                },
                            )
                            .await;
                    }
                }
            }
        })
    }

    async fn wait_if_paused(&self) -> Result<()> {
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

    async fn ensure_cdp(&self) -> Result<CdpClient> {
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

    async fn emit_state_changed(&self, status: &BrowserStatus) {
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

    async fn set_action_label(&self, label: Option<String>) {
        let mut guard = self.inner.state.lock().await;
        guard.action_label = label;
    }

    async fn refresh_page_meta(&self, cdp: &CdpClient) -> (String, String) {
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

    async fn collect_recent_errors(&self) -> (Vec<BrowserConsoleEntry>, Vec<BrowserNetworkError>) {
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

    async fn resolve_target(
        &self,
        cdp: &CdpClient,
        element_id: Option<usize>,
        selector: Option<&str>,
        x: Option<f64>,
        y: Option<f64>,
    ) -> Result<(f64, f64, String)> {
        if let Some(id) = element_id {
            let guard = self.inner.state.lock().await;
            if let Some((cx, cy, label)) = guard.element_coords.get(&id) {
                return Ok((*cx, *cy, label.clone()));
            }
            return Err(CoreError::InvalidParams(format!(
                "unknown element_id {id}; run browser_snapshot first to refresh element IDs"
            )));
        }

        if let Some(sel) = selector.filter(|s| !s.trim().is_empty()) {
            let sel_json = serde_json::to_string(sel)?;
            let expr = format!(
                r#"(() => {{
  const el = document.querySelector({sel_json});
  if (!el) return null;
  el.scrollIntoView({{ block: 'center', inline: 'center', behavior: 'instant' }});
  const rect = el.getBoundingClientRect();
  const label = (el.getAttribute('aria-label') || el.innerText || el.getAttribute('placeholder') || el.tagName || '').replace(/\s+/g, ' ').trim().slice(0, 60);
  return {{ x: rect.left + rect.width * 0.5, y: rect.top + rect.height * 0.5, label }};
}})()"#
            );
            let val = eval_js_value(cdp, &expr, false).await?;
            if let (Some(cx), Some(cy)) = (
                val.get("x").and_then(Value::as_f64),
                val.get("y").and_then(Value::as_f64),
            ) {
                let label = val
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                return Ok((cx, cy, label));
            }
            return Err(CoreError::InvalidParams(format!(
                "selector '{sel}' did not match any visible element"
            )));
        }

        if let (Some(cx), Some(cy)) = (x, y) {
            return Ok((cx, cy, String::new()));
        }

        Err(CoreError::InvalidParams(
            "provide one of element_id, selector, or (x, y) coordinates".to_string(),
        ))
    }

    async fn animate_cursor_click(&self, cdp: &CdpClient, x: f64, y: f64, label: &str) {
        {
            let mut guard = self.inner.state.lock().await;
            guard.cursor_x = x;
            guard.cursor_y = y;
            guard.action_label = Some(label.to_string());
        }
        let _ = eval_script_ignore_result(cdp, AI_CURSOR_INIT_SCRIPT).await;
        let label_json = serde_json::to_string(label).unwrap_or_else(|_| "\"\"".to_string());
        let expr = format!(
            "window.__feroCursor ? window.__feroCursor.clickAt({x:.1}, {y:.1}, {label_json}) : Promise.resolve()"
        );
        let _ = eval_js_value(cdp, &expr, true).await;
    }

    async fn show_cursor_hint(&self, cdp: &CdpClient, label: &str) {
        {
            let mut guard = self.inner.state.lock().await;
            guard.action_label = Some(label.to_string());
        }
        let _ = eval_script_ignore_result(cdp, AI_CURSOR_INIT_SCRIPT).await;
        let label_json = serde_json::to_string(label).unwrap_or_else(|_| "\"\"".to_string());
        let expr =
            format!("window.__feroCursor ? window.__feroCursor.typeHint({label_json}) : null");
        let _ = eval_script_ignore_result(cdp, &expr).await;
    }
}

fn build_status(state: &BrowserRuntimeState, paused_by_user: bool) -> BrowserStatus {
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

fn find_free_loopback_port() -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

async fn poll_page_websocket_url(port: u16) -> Result<String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|err| CoreError::Transport(format!("failed to build HTTP client: {err}")))?;

    let list_url = format!("http://127.0.0.1:{port}/json/list");
    let deadline = Instant::now() + Duration::from_secs(10);

    while Instant::now() < deadline {
        if let Ok(resp) = client.get(&list_url).send().await {
            if let Ok(targets) = resp.json::<Vec<Value>>().await {
                if let Some(ws) = targets
                    .iter()
                    .find(|t| t.get("type").and_then(Value::as_str) == Some("page"))
                    .and_then(|t| t.get("webSocketDebuggerUrl"))
                    .and_then(Value::as_str)
                {
                    return Ok(ws.to_string());
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }

    Err(CoreError::SandboxTimeout {
        timeout_ms: 10_000,
        detail: format!("timed out waiting for Chromium CDP endpoint on port {port}"),
    })
}

async fn wait_for_document_ready(cdp: &CdpClient, max_wait: Duration) {
    let deadline = Instant::now() + max_wait;
    while Instant::now() < deadline {
        if let Ok(val) = eval_js_value(cdp, "document.readyState", false).await {
            if matches!(val.as_str(), Some("interactive" | "complete")) {
                tokio::time::sleep(Duration::from_millis(180)).await;
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

async fn eval_script_ignore_result(cdp: &CdpClient, expression: &str) -> Result<()> {
    let _ = cdp
        .call(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "returnByValue": false,
                "awaitPromise": false,
            }),
        )
        .await?;
    Ok(())
}

async fn eval_js_value(cdp: &CdpClient, expression: &str, await_promise: bool) -> Result<Value> {
    let res = cdp
        .call(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "returnByValue": true,
                "awaitPromise": await_promise,
            }),
        )
        .await?;

    if let Some(exc) = res.get("exceptionDetails") {
        let msg = exc
            .get("exception")
            .and_then(|e| e.get("description"))
            .and_then(Value::as_str)
            .or_else(|| exc.get("text").and_then(Value::as_str))
            .unwrap_or("JavaScript evaluation threw an exception");
        return Err(CoreError::SandboxFailed(msg.to_string()));
    }

    Ok(res
        .get("result")
        .and_then(|r| r.get("value"))
        .cloned()
        .unwrap_or(Value::Null))
}

async fn dispatch_key_combo(cdp: &CdpClient, combo: &str) -> Result<()> {
    let spec = parse_key_combo(combo);
    let mut down = json!({
        "type": "rawKeyDown",
        "modifiers": spec.modifiers,
        "key": spec.key,
        "code": spec.code,
        "windowsVirtualKeyCode": spec.windows_vk,
        "nativeVirtualKeyCode": spec.windows_vk,
    });
    if let Some(ref txt) = spec.text {
        down["text"] = json!(txt);
        down["unmodifiedText"] = json!(txt);
    }
    cdp.call("Input.dispatchKeyEvent", down).await?;

    cdp.call(
        "Input.dispatchKeyEvent",
        json!({
            "type": "keyUp",
            "modifiers": spec.modifiers,
            "key": spec.key,
            "code": spec.code,
            "windowsVirtualKeyCode": spec.windows_vk,
            "nativeVirtualKeyCode": spec.windows_vk,
        }),
    )
    .await?;
    Ok(())
}

fn normalize_mouse_button(button: &str) -> &'static str {
    match button.trim().to_ascii_lowercase().as_str() {
        "right" => "right",
        "middle" => "middle",
        _ => "left",
    }
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in input.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// Minimal stdlib-only RFC 4648 base64 decoder used for CDP PNG screenshot payloads.
fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity((input.len() / 4) * 3);
    let mut buf = [0_u8; 4];
    let mut len = 0_usize;

    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        buf[len] = byte;
        len += 1;
        if len == 4 {
            let a = decode_b64_digit(buf[0])?;
            let b = decode_b64_digit(buf[1])?;
            out.push((a << 2) | (b >> 4));

            if buf[2] != b'=' {
                let c = decode_b64_digit(buf[2])?;
                out.push((b << 4) | (c >> 2));
                if buf[3] != b'=' {
                    let d = decode_b64_digit(buf[3])?;
                    out.push((c << 6) | d);
                }
            }
            len = 0;
        }
    }

    if len != 0 {
        return Err(CoreError::SandboxFailed(
            "invalid base64 payload length".to_string(),
        ));
    }
    Ok(out)
}

fn decode_b64_digit(byte: u8) -> Result<u8> {
    match byte {
        b'A'..=b'Z' => Ok(byte - b'A'),
        b'a'..=b'z' => Ok(byte - b'a' + 26),
        b'0'..=b'9' => Ok(byte - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(CoreError::SandboxFailed(format!(
            "invalid base64 byte: 0x{byte:02x}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_decoder_roundtrips_standard_vectors() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("Zg==").unwrap(), b"f");
        assert_eq!(decode_base64("Zm8=").unwrap(), b"fo");
        assert_eq!(decode_base64("Zm9v").unwrap(), b"foo");
        assert_eq!(decode_base64("Zm9vYmFy").unwrap(), b"foobar");
        assert_eq!(decode_base64("Zm9v\nYmFy").unwrap(), b"foobar");
        assert!(decode_base64("abc").is_err());
        assert!(decode_base64("!!!!").is_err());
    }
}
