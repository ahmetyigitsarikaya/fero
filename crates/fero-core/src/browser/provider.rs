//! `BrowserProvider` implementing `ToolProvider` to expose interactive sandboxed
//! Chromium tools under `CapabilityTag::WebBrowse`.

use std::path::Path;

use fero_protocol::CapabilityTag;
use serde_json::{json, Value};

use crate::error::{CoreError, Result};
use crate::tool_platform::{ToolProvider, ToolSpec};
use crate::tools::ToolOutput;

use super::BrowserManager;

/// Pluggable tool provider bridging `BrowserManager` to the agent tool registry.
pub struct BrowserProvider {
    manager: BrowserManager,
}

impl BrowserProvider {
    pub fn new(manager: BrowserManager) -> Self {
        Self { manager }
    }

    pub fn tool_specs() -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "browser_open".to_string(),
                description: "Launch the sandboxed Chromium browser (with live screencast and AI cursor) and optionally navigate to a URL.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "url": {
                            "type": "string",
                            "description": "Optional initial URL to open."
                        },
                        "headless": {
                            "type": "boolean",
                            "description": "Run headless (default true) or with a visible window (false)."
                        }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::WebBrowse,
            },
            ToolSpec {
                name: "browser_navigate".to_string(),
                description: "Navigate the active sandboxed browser tab to a URL and wait for the document to load.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "url": {
                            "type": "string",
                            "description": "Destination http(s) URL."
                        }
                    },
                    "required": ["url"],
                    "additionalProperties": false
                }),
                capability: CapabilityTag::WebBrowse,
            },
            ToolSpec {
                name: "browser_snapshot".to_string(),
                description: "Inspect visible interactive DOM elements (assigning numeric element_id values for clicking/typing), page text excerpt, and recent console/network errors.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "max_elements": {
                            "type": "integer",
                            "description": "Maximum number of interactive elements to return (default 80, max 300)."
                        }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::WebBrowse,
            },
            ToolSpec {
                name: "browser_click".to_string(),
                description: "Glide the AI cursor to a target element_id, CSS selector, or (x, y) viewport coordinate and click it.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "element_id": {
                            "type": "integer",
                            "description": "Numeric element ID from the latest browser_snapshot."
                        },
                        "selector": {
                            "type": "string",
                            "description": "CSS selector to resolve and click."
                        },
                        "x": {
                            "type": "number",
                            "description": "Viewport X coordinate (paired with y)."
                        },
                        "y": {
                            "type": "number",
                            "description": "Viewport Y coordinate (paired with x)."
                        },
                        "button": {
                            "type": "string",
                            "enum": ["left", "right", "middle"],
                            "description": "Mouse button (default 'left')."
                        },
                        "click_count": {
                            "type": "integer",
                            "description": "Number of clicks (1 for single, 2 for double; default 1)."
                        }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::WebBrowse,
            },
            ToolSpec {
                name: "browser_type".to_string(),
                description: "Focus an optional target element and type text into the page, with optional clear-first and Enter submission.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "element_id": {
                            "type": "integer",
                            "description": "Optional element ID from browser_snapshot to click before typing."
                        },
                        "selector": {
                            "type": "string",
                            "description": "Optional CSS selector to click before typing."
                        },
                        "text": {
                            "type": "string",
                            "description": "Text to insert."
                        },
                        "clear_first": {
                            "type": "boolean",
                            "description": "Select all and delete existing input contents before typing (default false)."
                        },
                        "press_enter": {
                            "type": "boolean",
                            "description": "Press Enter after typing (default false)."
                        }
                    },
                    "required": ["text"],
                    "additionalProperties": false
                }),
                capability: CapabilityTag::WebBrowse,
            },
            ToolSpec {
                name: "browser_press_key".to_string(),
                description: "Dispatch a single key or modifier shortcut combo (e.g. 'Enter', 'Escape', 'Control+A', 'Alt+Left').".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "combo": {
                            "type": "string",
                            "description": "Key or modifier+key combination."
                        }
                    },
                    "required": ["combo"],
                    "additionalProperties": false
                }),
                capability: CapabilityTag::WebBrowse,
            },
            ToolSpec {
                name: "browser_scroll".to_string(),
                description: "Scroll the active browser viewport or a target scrollable selector by (delta_x, delta_y) pixels.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "delta_x": {
                            "type": "number",
                            "description": "Horizontal scroll delta in pixels (default 0)."
                        },
                        "delta_y": {
                            "type": "number",
                            "description": "Vertical scroll delta in pixels (positive scrolls down, default 500)."
                        },
                        "selector": {
                            "type": "string",
                            "description": "Optional CSS selector to scroll over."
                        }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::WebBrowse,
            },
            ToolSpec {
                name: "browser_screenshot".to_string(),
                description: "Capture a PNG screenshot of the browser viewport (or full page) and save it under .fero/state/screenshots/.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "full_page": {
                            "type": "boolean",
                            "description": "Capture beyond the current viewport (default false)."
                        }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::WebBrowse,
            },
            ToolSpec {
                name: "browser_console_and_network".to_string(),
                description: "Return captured browser console messages and failed/4xx+/5xx network requests.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "clear": {
                            "type": "boolean",
                            "description": "Clear the buffers after reading (default false)."
                        }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::WebBrowse,
            },
            ToolSpec {
                name: "browser_set_viewport".to_string(),
                description: "Resize the browser viewport using a device preset ('desktop' 1280x800, 'tablet' 768x1024, 'mobile' 390x844) or custom width/height/mobile dimensions.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "preset": {
                            "type": "string",
                            "enum": ["desktop", "tablet", "mobile"],
                            "description": "Viewport device preset ('desktop', 'tablet', or 'mobile')."
                        },
                        "width": {
                            "type": "integer",
                            "description": "Custom viewport width in CSS pixels."
                        },
                        "height": {
                            "type": "integer",
                            "description": "Custom viewport height in CSS pixels."
                        },
                        "mobile": {
                            "type": "boolean",
                            "description": "Whether to emulate a mobile device (deviceScaleFactor=2, mobile=true)."
                        }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::WebBrowse,
            },
            ToolSpec {
                name: "browser_close".to_string(),
                description: "Close the sandboxed Chromium browser and clean up its temporary profile directory.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
                capability: CapabilityTag::WebBrowse,
            },
        ]
    }
}

#[async_trait::async_trait]
impl ToolProvider for BrowserProvider {
    fn capability(&self) -> CapabilityTag {
        CapabilityTag::WebBrowse
    }

    fn specs(&self) -> Vec<ToolSpec> {
        Self::tool_specs()
    }

    async fn execute(
        &self,
        tool_name: &str,
        args: &Value,
        _workspace: &Path,
    ) -> Result<ToolOutput> {
        let value = match tool_name {
            "browser_open" => {
                let url = args.get("url").and_then(Value::as_str);
                let headless = args
                    .get("headless")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let status = self.manager.open(url, headless).await?;
                serde_json::to_value(status)?
            }
            "browser_navigate" => {
                let url = args
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| CoreError::InvalidParams("missing required 'url'".into()))?;
                self.manager.navigate(url).await?
            }
            "browser_snapshot" => {
                let max_elements = args
                    .get("max_elements")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize)
                    .unwrap_or(80);
                self.manager.snapshot(max_elements).await?
            }
            "browser_click" => {
                let element_id = args
                    .get("element_id")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                let selector = args.get("selector").and_then(Value::as_str);
                let x = args.get("x").and_then(Value::as_f64);
                let y = args.get("y").and_then(Value::as_f64);
                let button = args.get("button").and_then(Value::as_str).unwrap_or("left");
                let click_count = args
                    .get("click_count")
                    .and_then(Value::as_i64)
                    .map(|v| v as i32)
                    .unwrap_or(1);
                self.manager
                    .click(element_id, selector, x, y, button, click_count)
                    .await?
            }
            "browser_type" => {
                let element_id = args
                    .get("element_id")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                let selector = args.get("selector").and_then(Value::as_str);
                let text = args
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| CoreError::InvalidParams("missing required 'text'".into()))?;
                let clear_first = args
                    .get("clear_first")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let press_enter = args
                    .get("press_enter")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.manager
                    .type_text(element_id, selector, text, clear_first, press_enter)
                    .await?
            }
            "browser_press_key" => {
                let combo = args
                    .get("combo")
                    .and_then(Value::as_str)
                    .ok_or_else(|| CoreError::InvalidParams("missing required 'combo'".into()))?;
                self.manager.press_key(combo).await?
            }
            "browser_scroll" => {
                let delta_x = args.get("delta_x").and_then(Value::as_f64).unwrap_or(0.0);
                let delta_y = args.get("delta_y").and_then(Value::as_f64).unwrap_or(500.0);
                let selector = args.get("selector").and_then(Value::as_str);
                self.manager.scroll(delta_x, delta_y, selector).await?
            }
            "browser_screenshot" => {
                let full_page = args
                    .get("full_page")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.manager.screenshot(full_page).await?
            }
            "browser_console_and_network" => {
                let clear = args.get("clear").and_then(Value::as_bool).unwrap_or(false);
                self.manager.console_and_network(clear).await?
            }
            "browser_set_viewport" => {
                let preset = args.get("preset").and_then(Value::as_str);
                let (base_w, base_h, base_mobile) = match preset {
                    Some("desktop") | None => (1280_u32, 800_u32, false),
                    Some("tablet") => (768_u32, 1024_u32, true),
                    Some("mobile") => (390_u32, 844_u32, true),
                    Some(other) => {
                        return Err(CoreError::InvalidParams(format!(
                                "unknown viewport preset '{other}'; expected 'desktop', 'tablet', or 'mobile'"
                            )));
                    }
                };
                let width = args
                    .get("width")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(base_w);
                let height = args
                    .get("height")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(base_h);
                let mobile = args
                    .get("mobile")
                    .and_then(Value::as_bool)
                    .unwrap_or(base_mobile);
                let status = self.manager.set_viewport(width, height, mobile).await?;
                serde_json::to_value(status)?
            }
            "browser_close" => {
                let status = self.manager.close().await?;
                serde_json::to_value(status)?
            }
            other => {
                return Err(CoreError::CapabilityNotFound(format!(
                    "unknown browser tool '{other}'"
                )));
            }
        };

        Ok(ToolOutput { ok: true, value })
    }
}
