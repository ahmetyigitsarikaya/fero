//! Browser navigation, input, cursor animation, and human takeover actions.

use std::time::Duration;

use serde_json::{json, Value};

use crate::error::{CoreError, Result};

use super::cdp::{parse_key_combo, CdpClient};
use super::cursor::{AI_CURSOR_INIT_SCRIPT, STEALTH_INIT_SCRIPT};
use super::session::wait_for_document_ready;
use super::snapshot::{eval_js_value, eval_script_ignore_result, truncate_chars};
use super::BrowserManager;

pub(crate) fn validate_browser_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidParams("url cannot be empty".to_string()));
    }
    if trimmed.eq_ignore_ascii_case("about:blank") {
        return Ok("about:blank".to_string());
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|e| CoreError::InvalidParams(format!("invalid browser url '{trimmed}': {e}")))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed.to_string()),
        scheme => Err(CoreError::PermissionDenied(format!(
            "unsupported browser URL scheme '{scheme}': only http, https, and about:blank are allowed"
        ))),
    }
}

impl BrowserManager {
    pub async fn navigate(&self, url: &str) -> Result<Value> {
        let trimmed = validate_browser_url(url)?;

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

#[cfg(test)]
mod tests {
    use super::validate_browser_url;

    #[test]
    fn browser_navigate_blocks_dangerous_url_schemes() {
        assert!(validate_browser_url("https://example.com/path?a=1").is_ok());
        assert!(validate_browser_url("http://127.0.0.1:3000").is_ok());
        assert!(validate_browser_url("about:blank").is_ok());

        for blocked in [
            "",
            "file:///etc/passwd",
            "file:///C:/Windows/System32/drivers/etc/hosts",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "chrome://settings",
            "view-source:https://example.com",
        ] {
            assert!(
                validate_browser_url(blocked).is_err(),
                "expected '{blocked}' to be blocked"
            );
        }
    }
}
