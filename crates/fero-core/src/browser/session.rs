//! Browser lifecycle: launching Chromium, CDP event/screencast loop, and closing.

use std::net::TcpListener;
use std::time::{Duration, Instant};

use fero_protocol::DaemonEvent;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::error::{CoreError, Result};
use crate::process_util::{assign_child_to_job, configure_hidden_tokio_command, kill_process_tree};

use super::cdp::{CdpClient, CdpEvent};
use super::cursor::{AI_CURSOR_INIT_SCRIPT, STEALTH_INIT_SCRIPT};
use super::snapshot::{eval_js_value, eval_script_ignore_result};
use super::{
    discover_chromium_binary, BrowserConsoleEntry, BrowserManager, BrowserNetworkError,
    BrowserStatus, DEFAULT_VIEWPORT_HEIGHT, DEFAULT_VIEWPORT_WIDTH, FRAME_THROTTLE_MS,
    MAX_CONSOLE_ENTRIES, MAX_NETWORK_ERRORS,
};

impl BrowserManager {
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

pub(super) async fn wait_for_document_ready(cdp: &CdpClient, max_wait: Duration) {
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
