//! Browser DOM snapshots, screenshots, element picking, and JS evaluation.

use std::collections::HashMap;

use chrono::Utc;
use serde_json::{json, Value};

use crate::error::{CoreError, Result};

use super::cdp::CdpClient;
use super::{
    BrowserConsoleEntry, BrowserManager, BrowserNetworkError, BrowserStatus,
    DEFAULT_VIEWPORT_HEIGHT, DEFAULT_VIEWPORT_WIDTH,
};

impl BrowserManager {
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
}

pub(super) async fn eval_script_ignore_result(cdp: &CdpClient, expression: &str) -> Result<()> {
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

pub(super) async fn eval_js_value(
    cdp: &CdpClient,
    expression: &str,
    await_promise: bool,
) -> Result<Value> {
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

pub(super) fn truncate_chars(input: &str, max_chars: usize) -> String {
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
pub(super) fn decode_base64(input: &str) -> Result<Vec<u8>> {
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
