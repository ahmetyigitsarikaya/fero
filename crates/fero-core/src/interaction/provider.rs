//! `InteractionProvider` implementing `ToolProvider` for all 10 `fi_*` desktop
//! interaction tools under `CapabilityTag::DesktopInteraction`.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use fero_protocol::interaction::{
    AnnotationKind, InteractionMode, InteractionRect, InteractionState,
};
use fero_protocol::{CapabilityTag, DaemonEvent};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::error::{CoreError, Result};
use crate::tool_platform::{ToolProvider, ToolSpec};
use crate::tools::ToolOutput;

use super::arbiter::InteractionArbiter;
use super::{capture, input, uia, InteractionManager};

/// Pluggable tool provider bridging `InteractionManager` to the agent tool registry.
pub struct InteractionProvider {
    manager: InteractionManager,
}

impl InteractionProvider {
    pub fn new(manager: InteractionManager) -> Self {
        Self { manager }
    }

    pub fn tool_specs() -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "fi_list_windows".to_string(),
                description: "List visible top-level desktop windows with title, HWND, bounds, and active status.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
                capability: CapabilityTag::DesktopInteraction,
            },
            ToolSpec {
                name: "fi_inspect_ui".to_string(),
                description: "Primary zero-vision UI inspection via Windows UI Automation. Returns compact interactive elements (e1..e80) with bounds and values.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "window_title": {
                            "type": "string",
                            "description": "Optional case-insensitive window title substring (defaults to foreground window)."
                        },
                        "max_elements": {
                            "type": "integer",
                            "description": "Maximum interactive controls to return (clamped to 10..80, default 50)."
                        }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::DesktopInteraction,
            },
            ToolSpec {
                name: "fi_capture_screen".to_string(),
                description: "Capture a 720p JPEG screenshot (with optional Set-of-Mark boxes) only when screen content changed (frame_diff >= 0.005 or force=true).".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "window_title": {
                            "type": "string",
                            "description": "Optional window title substring to crop capture to."
                        },
                        "show_som": {
                            "type": "boolean",
                            "description": "Overlay Set-of-Mark bounding boxes from the latest fi_inspect_ui snapshot (default false)."
                        },
                        "force": {
                            "type": "boolean",
                            "description": "Bypass frame-diff deduplication and always return JPEG (default false)."
                        }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::DesktopInteraction,
            },
            ToolSpec {
                name: "fi_annotate".to_string(),
                description: "Draw a non-intrusive visual highlight, circle, arrow, or callout on the transparent desktop overlay (works in Guide and Autopilot modes).".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "element_id": {
                            "type": "string",
                            "description": "Optional UIA element ID (e.g. 'e1') from fi_inspect_ui."
                        },
                        "x": { "type": "number", "description": "Rectangle X coordinate." },
                        "y": { "type": "number", "description": "Rectangle Y coordinate." },
                        "width": { "type": "number", "description": "Rectangle width." },
                        "height": { "type": "number", "description": "Rectangle height." },
                        "kind": {
                            "type": "string",
                            "enum": ["highlight", "circle", "arrow", "callout"],
                            "description": "Annotation visual primitive (default 'highlight')."
                        },
                        "label": { "type": "string", "description": "Optional short label or callout text." },
                        "ttl_ms": { "type": "integer", "description": "Auto-fade duration in milliseconds (default 4000)." },
                        "agent_id": { "type": "string", "description": "Optional agent identifier for color attribution." }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::DesktopInteraction,
            },
            ToolSpec {
                name: "fi_clear_annotations".to_string(),
                description: "Clear desktop overlay annotations for a specific agent or all agents.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "agent_id": {
                            "type": "string",
                            "description": "Optional agent ID whose annotations to clear; omit to clear all."
                        }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::DesktopInteraction,
            },
            ToolSpec {
                name: "fi_click".to_string(),
                description: "Glide the desktop cursor via Bezier trajectory to an element_id or (x, y) coordinate and click (Autopilot mode only).".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "element_id": {
                            "type": "string",
                            "description": "UIA element ID (e.g. 'e1') from fi_inspect_ui."
                        },
                        "x": { "type": "number", "description": "Target X coordinate." },
                        "y": { "type": "number", "description": "Target Y coordinate." },
                        "button": {
                            "type": "string",
                            "enum": ["left", "right", "middle"],
                            "description": "Mouse button (default 'left')."
                        },
                        "click_count": {
                            "type": "integer",
                            "description": "Number of clicks (1 or 2, default 1)."
                        },
                        "label": {
                            "type": "string",
                            "description": "Optional action label for destructive-action safety check and cursor HUD."
                        },
                        "agent_id": { "type": "string", "description": "Optional agent identifier." }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::DesktopInteraction,
            },
            ToolSpec {
                name: "fi_type".to_string(),
                description: "Type Unicode text into the focused desktop control (optionally clicking an element_id first; Autopilot mode only).".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "text": { "type": "string", "description": "Text to type." },
                        "element_id": {
                            "type": "string",
                            "description": "Optional UIA element ID to click before typing."
                        },
                        "press_enter": {
                            "type": "boolean",
                            "description": "Press Enter after typing (default false)."
                        },
                        "agent_id": { "type": "string", "description": "Optional agent identifier." }
                    },
                    "required": ["text"],
                    "additionalProperties": false
                }),
                capability: CapabilityTag::DesktopInteraction,
            },
            ToolSpec {
                name: "fi_hotkey".to_string(),
                description: "Press and release a keyboard shortcut combination such as ['Ctrl', 'S'] or ['Alt', 'Tab'] (Autopilot mode only).".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "keys": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Ordered key names (modifiers first, e.g. ['Ctrl', 'Shift', 'S'])."
                        },
                        "agent_id": { "type": "string", "description": "Optional agent identifier." }
                    },
                    "required": ["keys"],
                    "additionalProperties": false
                }),
                capability: CapabilityTag::DesktopInteraction,
            },
            ToolSpec {
                name: "fi_claim_identity".to_string(),
                description: "Claim a concise, memorable 1-word display name and optional short role for this agent in the FeroInteraction cursor HUD and roster.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "name": {
                            "type": "string",
                            "description": "Short, memorable 1-word display name (e.g. 'Scout', 'Builder', 'Atlas')."
                        },
                        "short_role": {
                            "type": "string",
                            "description": "Optional short role label (e.g. 'UI Inspector', 'Form Filler')."
                        },
                        "agent_id": {
                            "type": "string",
                            "description": "Optional agent identifier."
                        }
                    },
                    "required": ["name"],
                    "additionalProperties": false
                }),
                capability: CapabilityTag::DesktopInteraction,
            },
            ToolSpec {
                name: "fi_scroll".to_string(),
                description: "Scroll the mouse wheel vertically/horizontally at the current or target coordinate (Autopilot mode only).".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "delta_x": { "type": "integer", "description": "Horizontal wheel delta (default 0)." },
                        "delta_y": { "type": "integer", "description": "Vertical wheel delta in Win32 wheel units (positive=up, negative=down, default -360)." },
                        "x": { "type": "number", "description": "Optional X coordinate to move cursor to before scrolling." },
                        "y": { "type": "number", "description": "Optional Y coordinate to move cursor to before scrolling." },
                        "agent_id": { "type": "string", "description": "Optional agent identifier." }
                    },
                    "additionalProperties": false
                }),
                capability: CapabilityTag::DesktopInteraction,
            },
        ]
    }

    fn resolve_target_rect(&self, args: &Value) -> Result<InteractionRect> {
        if let Some(eid) = args.get("element_id").and_then(Value::as_str) {
            if let Some(rect) = self.manager.arbiter().resolve_element_rect(eid) {
                return Ok(rect);
            }
            return Err(CoreError::InvalidParams(format!(
                "unknown element_id '{eid}'; call fi_inspect_ui first"
            )));
        }
        let x = args
            .get("x")
            .and_then(Value::as_f64)
            .ok_or_else(|| CoreError::InvalidParams("provide element_id or (x, y)".into()))?;
        let y = args
            .get("y")
            .and_then(Value::as_f64)
            .ok_or_else(|| CoreError::InvalidParams("provide element_id or (x, y)".into()))?;
        let width = args.get("width").and_then(Value::as_f64).unwrap_or(24.0);
        let height = args.get("height").and_then(Value::as_f64).unwrap_or(24.0);
        Ok(InteractionRect {
            x,
            y,
            width,
            height,
        })
    }

    fn ensure_active(&self) -> Result<()> {
        let cfg = self.manager.arbiter().config_snapshot();
        if !cfg.enabled || cfg.default_mode == InteractionMode::Off {
            return Err(CoreError::PermissionDenied(
                "FeroInteraction is disabled (Off). Enable it in settings or config.".into(),
            ));
        }
        Ok(())
    }

    async fn glide_cursor_to(
        &self,
        agent_id: &str,
        target_x: f64,
        target_y: f64,
        token: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        let cfg = self.manager.arbiter().config_snapshot();
        let identity = self.manager.arbiter().ensure_agent_identity(agent_id).await;
        let from = self
            .manager
            .arbiter()
            .last_cursor_position(agent_id)
            .unwrap_or((320.0, 200.0));
        let points = input::cubic_bezier_points(from, (target_x, target_y), cfg.cursor_speed);

        for (px, py) in points {
            if token.is_cancelled() {
                return Err(CoreError::PermissionDenied(
                    "emergency takeover aborted cursor movement".into(),
                ));
            }

            self.manager
                .arbiter()
                .record_cursor_position(agent_id, px, py);

            let _ = self
                .manager
                .arbiter()
                .bus()
                .broadcast_live(
                    None,
                    DaemonEvent::InteractionCursorUpdate {
                        agent_id: agent_id.to_string(),
                        agent_label: identity.display_name.clone(),
                        display_name: identity.display_name.clone(),
                        accent_color: identity.color_hex.clone(),
                        color_hex: identity.color_hex.clone(),
                        x: px,
                        y: py,
                        clicking: false,
                        state: InteractionState::Acting,
                    },
                )
                .await;

            tokio::time::sleep(Duration::from_millis(8)).await;
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl ToolProvider for InteractionProvider {
    fn capability(&self) -> CapabilityTag {
        CapabilityTag::DesktopInteraction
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
        self.ensure_active()?;
        let agent_id = args
            .get("agent_id")
            .and_then(Value::as_str)
            .unwrap_or("main")
            .to_string();

        match tool_name {
            "fi_claim_identity" => {
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| CoreError::InvalidParams("name is required".into()))?;
                let short_role = args.get("short_role").and_then(Value::as_str);

                let identity = self
                    .manager
                    .arbiter()
                    .claim_identity(&agent_id, name, short_role)
                    .await;

                let (x, y) = self
                    .manager
                    .arbiter()
                    .last_cursor_position(&agent_id)
                    .unwrap_or_else(|| {
                        self.manager
                            .arbiter()
                            .record_cursor_position(&agent_id, 280.0, 160.0);
                        (280.0, 160.0)
                    });
                let _ = self
                    .manager
                    .arbiter()
                    .bus()
                    .broadcast_live(
                        None,
                        DaemonEvent::InteractionCursorUpdate {
                            agent_id: identity.agent_id.clone(),
                            agent_label: identity.display_name.clone(),
                            display_name: identity.display_name.clone(),
                            accent_color: identity.color_hex.clone(),
                            color_hex: identity.color_hex.clone(),
                            x,
                            y,
                            clicking: false,
                            state: identity.state,
                        },
                    )
                    .await;

                Ok(ToolOutput {
                    ok: true,
                    value: json!({
                        "identity": identity,
                    }),
                })
            }
            "fi_list_windows" => {
                let windows = tokio::task::spawn_blocking(uia::list_windows)
                    .await
                    .map_err(|e| CoreError::Hook(format!("list_windows join error: {e}")))??;
                Ok(ToolOutput {
                    ok: true,
                    value: json!({ "windows": windows }),
                })
            }
            "fi_inspect_ui" => {
                let _ = self
                    .manager
                    .arbiter()
                    .ensure_agent_identity(&agent_id)
                    .await;
                self.manager
                    .arbiter()
                    .set_agent_state(&agent_id, InteractionState::Inspecting)
                    .await;
                self.manager
                    .arbiter()
                    .set_state(InteractionState::Inspecting)
                    .await;
                let window_title = args
                    .get("window_title")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let max_elements = args
                    .get("max_elements")
                    .and_then(Value::as_u64)
                    .unwrap_or(50) as usize;

                let (win, elements) = tokio::task::spawn_blocking(move || {
                    uia::inspect_ui(window_title.as_deref(), max_elements)
                })
                .await
                .map_err(|e| CoreError::Hook(format!("inspect_ui join error: {e}")))??;

                let mut map = HashMap::with_capacity(elements.len());
                for el in &elements {
                    map.insert(el.id.clone(), el.bounds);
                }
                self.manager.arbiter().set_uia_elements(map);

                let compact = uia::format_uia_compact(win.as_ref(), &elements);
                self.manager
                    .arbiter()
                    .set_state(InteractionState::Idle)
                    .await;

                Ok(ToolOutput {
                    ok: true,
                    value: json!({
                        "window": win,
                        "elements": elements,
                        "compact": compact,
                    }),
                })
            }
            "fi_capture_screen" => {
                let window_title = args
                    .get("window_title")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let show_som = args
                    .get("show_som")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);

                let win_rect = if let Some(ref title) = window_title {
                    let needle = title.to_lowercase();
                    let wins = tokio::task::spawn_blocking(uia::list_windows)
                        .await
                        .map_err(|e| CoreError::Hook(format!("list_windows join error: {e}")))??;
                    wins.into_iter()
                        .find(|w| w.title.to_lowercase().contains(&needle))
                        .map(|w| w.bounds)
                } else {
                    None
                };

                let (src_w, src_h, raw_bgra) =
                    tokio::task::spawn_blocking(move || capture::capture_screen_region(win_rect))
                        .await
                        .map_err(|e| CoreError::Hook(format!("capture join error: {e}")))??;

                let diff_score = self
                    .manager
                    .arbiter()
                    .check_and_update_frame(&raw_bgra, false);
                if !force && diff_score < 0.005 {
                    return Ok(ToolOutput {
                        ok: true,
                        value: json!({
                            "unchanged": true,
                            "diff_score": diff_score,
                        }),
                    });
                }

                self.manager
                    .arbiter()
                    .check_and_update_frame(&raw_bgra, true);

                let cfg = self.manager.arbiter().config_snapshot();
                let som_boxes = if show_som {
                    self.manager.arbiter().uia_boxes_snapshot()
                } else {
                    Vec::new()
                };

                let (out_w, out_h, jpeg_bytes) = tokio::task::spawn_blocking(move || {
                    capture::encode_jpeg_scaled(
                        &raw_bgra,
                        src_w,
                        src_h,
                        cfg.vision_max_width,
                        cfg.vision_jpeg_quality,
                        &som_boxes,
                    )
                })
                .await
                .map_err(|e| CoreError::Hook(format!("jpeg encode join error: {e}")))??;

                let image_base64 = capture::encode_base64(&jpeg_bytes);
                Ok(ToolOutput {
                    ok: true,
                    value: json!({
                        "unchanged": false,
                        "width": out_w,
                        "height": out_h,
                        "mime_type": "image/jpeg",
                        "image_base64": image_base64,
                        "diff_score": diff_score,
                    }),
                })
            }
            "fi_annotate" => {
                let rect = self.resolve_target_rect(args)?;
                let kind = match args
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("highlight")
                {
                    "circle" => AnnotationKind::Circle,
                    "arrow" => AnnotationKind::Arrow,
                    "callout" => AnnotationKind::Callout,
                    _ => AnnotationKind::Highlight,
                };
                let label = args
                    .get("label")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let ttl_ms = args.get("ttl_ms").and_then(Value::as_u64).unwrap_or(4000);
                let identity = self
                    .manager
                    .arbiter()
                    .ensure_agent_identity(&agent_id)
                    .await;
                let id = Uuid::new_v4().to_string();

                self.manager
                    .arbiter()
                    .set_agent_state(&agent_id, InteractionState::Guiding)
                    .await;
                let cx = rect.x + rect.width / 2.0;
                let cy = rect.y + rect.height / 2.0;
                self.manager
                    .arbiter()
                    .record_cursor_position(&agent_id, cx, cy);
                let _ = self
                    .manager
                    .arbiter()
                    .bus()
                    .broadcast_live(
                        None,
                        DaemonEvent::InteractionCursorUpdate {
                            agent_id: agent_id.clone(),
                            agent_label: identity.display_name.clone(),
                            display_name: identity.display_name.clone(),
                            accent_color: identity.color_hex.clone(),
                            color_hex: identity.color_hex.clone(),
                            x: cx,
                            y: cy,
                            clicking: false,
                            state: InteractionState::Guiding,
                        },
                    )
                    .await;
                self.manager
                    .arbiter()
                    .bus()
                    .broadcast_live(
                        None,
                        DaemonEvent::InteractionAnnotationUpsert {
                            id: id.clone(),
                            agent_id,
                            display_name: identity.display_name,
                            kind,
                            rect,
                            label,
                            accent_color: identity.color_hex.clone(),
                            color_hex: identity.color_hex,
                            ttl_ms,
                        },
                    )
                    .await;

                Ok(ToolOutput {
                    ok: true,
                    value: json!({ "annotation_id": id, "rect": rect }),
                })
            }
            "fi_clear_annotations" => {
                let target_agent = args
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let _ = self
                    .manager
                    .arbiter()
                    .bus()
                    .emit(
                        None,
                        DaemonEvent::InteractionAnnotationClear {
                            agent_id: target_agent,
                        },
                    )
                    .await;
                self.manager
                    .arbiter()
                    .set_state(InteractionState::Idle)
                    .await;
                Ok(ToolOutput {
                    ok: true,
                    value: json!({ "cleared": true }),
                })
            }
            "fi_click" => {
                let rect = self.resolve_target_rect(args)?;
                let cx = rect.x + rect.width * 0.5;
                let cy = rect.y + rect.height * 0.5;
                let button = args
                    .get("button")
                    .and_then(Value::as_str)
                    .unwrap_or("left")
                    .to_string();
                let click_count =
                    args.get("click_count").and_then(Value::as_u64).unwrap_or(1) as u32;
                let label = args
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();

                let cfg = self.manager.arbiter().config_snapshot();
                if !cfg.enabled || cfg.default_mode != InteractionMode::Autopilot {
                    return Err(CoreError::PermissionDenied(
                        "FeroInteraction fi_click yalnızca Otopilot (Autopilot) modunda izinlidir"
                            .into(),
                    ));
                }
                if self.manager.arbiter().state_snapshot() == InteractionState::PausedByUser {
                    return Err(CoreError::PermissionDenied(
                        "FeroInteraction kullanıcı tarafından duraklatıldı".into(),
                    ));
                }

                if InteractionArbiter::is_destructive_action(&label, &[]) {
                    self.manager
                        .arbiter()
                        .request_confirmation_if_destructive(&agent_id, &format!("Click: {label}"))
                        .await?;
                }

                self.manager.arm_safety_hook();
                let identity = self
                    .manager
                    .arbiter()
                    .ensure_agent_identity(&agent_id)
                    .await;
                self.manager
                    .arbiter()
                    .set_agent_state(&agent_id, InteractionState::Acting)
                    .await;

                let token = tokio_util::sync::CancellationToken::new();
                self.glide_cursor_to(&agent_id, cx, cy, &token).await?;

                self.manager
                    .arbiter()
                    .record_cursor_position(&agent_id, cx, cy);
                let _ = self
                    .manager
                    .arbiter()
                    .bus()
                    .broadcast_live(
                        None,
                        DaemonEvent::InteractionCursorUpdate {
                            agent_id: agent_id.clone(),
                            agent_label: identity.display_name.clone(),
                            display_name: identity.display_name,
                            accent_color: identity.color_hex.clone(),
                            color_hex: identity.color_hex,
                            x: cx,
                            y: cy,
                            clicking: true,
                            state: InteractionState::Acting,
                        },
                    )
                    .await;

                let btn_clone = button.clone();
                let click_res = tokio::task::spawn_blocking(move || {
                    input::background_mouse_click_at(cx, cy, &btn_clone, click_count)
                })
                .await
                .map_err(|e| CoreError::Hook(format!("background_mouse_click join error: {e}")))?;

                if let Ok(Some(hwnd)) = click_res {
                    self.manager.arbiter().record_target_hwnd(&agent_id, hwnd);
                }

                self.manager.disarm_safety_hook();
                self.manager
                    .arbiter()
                    .set_agent_state(&agent_id, InteractionState::Idle)
                    .await;
                let _ = click_res?;

                Ok(ToolOutput {
                    ok: true,
                    value: json!({
                        "clicked": { "x": cx, "y": cy, "button": button, "click_count": click_count },
                        "physical_cursor_untouched": true
                    }),
                })
            }
            "fi_type" => {
                let text = args
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| CoreError::InvalidParams("text is required".into()))?
                    .to_string();
                let press_enter = args
                    .get("press_enter")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);

                let optional_target = if args.get("element_id").is_some()
                    || (args.get("x").is_some() && args.get("y").is_some())
                {
                    Some(self.resolve_target_rect(args)?)
                } else {
                    None
                };

                let target_hwnd = if let Some(ref rect) = optional_target {
                    let cx = rect.x + rect.width * 0.5;
                    let cy = rect.y + rect.height * 0.5;
                    tokio::task::spawn_blocking(move || input::window_at_point(cx, cy))
                        .await
                        .ok()
                        .flatten()
                        .or_else(|| self.manager.arbiter().last_target_hwnd(&agent_id))
                } else {
                    self.manager.arbiter().last_target_hwnd(&agent_id)
                };

                let kb_lease = self
                    .manager
                    .arbiter()
                    .acquire_keyboard_lease(&agent_id, target_hwnd)
                    .await?;
                if InteractionArbiter::is_destructive_action(&text, &[]) {
                    self.manager
                        .arbiter()
                        .request_confirmation_if_destructive(&agent_id, &format!("Type: {text}"))
                        .await?;
                }

                self.manager.arm_safety_hook();

                if let Some(rect) = optional_target {
                    let cx = rect.x + rect.width * 0.5;
                    let cy = rect.y + rect.height * 0.5;
                    let token = kb_lease.token();
                    if let Err(e) = self.glide_cursor_to(&agent_id, cx, cy, &token).await {
                        self.manager.disarm_safety_hook();
                        kb_lease.release().await;
                        return Err(e);
                    }
                    let _ = tokio::task::spawn_blocking(move || {
                        input::background_mouse_click_at(cx, cy, "left", 1)
                    })
                    .await;
                }

                let text_clone = text.clone();
                let type_res = tokio::task::spawn_blocking(move || {
                    if let Some(hwnd) = target_hwnd {
                        input::background_type_to_hwnd(hwnd, &text_clone, press_enter)?;
                    } else {
                        input::type_unicode_text(&text_clone)?;
                        if press_enter {
                            input::press_hotkey(&["Enter".to_string()])?;
                        }
                    }
                    Ok::<(), CoreError>(())
                })
                .await
                .map_err(|e| CoreError::Hook(format!("background_type join error: {e}")))?;

                if let Some(hwnd) = target_hwnd {
                    self.manager.arbiter().record_target_hwnd(&agent_id, hwnd);
                }

                self.manager.disarm_safety_hook();
                kb_lease.release().await;
                type_res?;

                Ok(ToolOutput {
                    ok: true,
                    value: json!({
                        "typed_chars": text.chars().count(),
                        "press_enter": press_enter,
                        "isolated_window": target_hwnd.is_some()
                    }),
                })
            }
            "fi_hotkey" => {
                let keys_arr = args
                    .get("keys")
                    .and_then(Value::as_array)
                    .ok_or_else(|| CoreError::InvalidParams("keys array is required".into()))?;
                let keys: Vec<String> = keys_arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect();
                if keys.is_empty() {
                    return Err(CoreError::InvalidParams(
                        "keys array must not be empty".into(),
                    ));
                }

                let kb_lease = self
                    .manager
                    .arbiter()
                    .acquire_keyboard_lease(&agent_id, None)
                    .await?;
                if InteractionArbiter::is_destructive_action("", &keys) {
                    self.manager
                        .arbiter()
                        .request_confirmation_if_destructive(
                            &agent_id,
                            &format!("Hotkey: {}", keys.join("+")),
                        )
                        .await?;
                }

                self.manager.arm_safety_hook();

                let keys_clone = keys.clone();
                let hk_res = tokio::task::spawn_blocking(move || input::press_hotkey(&keys_clone))
                    .await
                    .map_err(|e| CoreError::Hook(format!("press_hotkey join error: {e}")))?;

                self.manager.disarm_safety_hook();
                kb_lease.release().await;
                hk_res?;

                Ok(ToolOutput {
                    ok: true,
                    value: json!({ "keys": keys }),
                })
            }
            "fi_scroll" => {
                let delta_x = args.get("delta_x").and_then(Value::as_i64).unwrap_or(0) as i32;
                let delta_y = args.get("delta_y").and_then(Value::as_i64).unwrap_or(-360) as i32;
                let target_xy = match (
                    args.get("x").and_then(Value::as_f64),
                    args.get("y").and_then(Value::as_f64),
                ) {
                    (Some(x), Some(y)) => Some((x, y)),
                    _ => self.manager.arbiter().last_cursor_position(&agent_id),
                };

                let cfg = self.manager.arbiter().config_snapshot();
                if !cfg.enabled || cfg.default_mode != InteractionMode::Autopilot {
                    return Err(CoreError::PermissionDenied(
                        "FeroInteraction fi_scroll yalnızca Otopilot (Autopilot) modunda izinlidir"
                            .into(),
                    ));
                }

                self.manager.arm_safety_hook();
                self.manager
                    .arbiter()
                    .set_agent_state(&agent_id, InteractionState::Acting)
                    .await;

                if let Some((x, y)) = target_xy {
                    let token = tokio_util::sync::CancellationToken::new();
                    self.glide_cursor_to(&agent_id, x, y, &token).await?;
                    let scroll_res = tokio::task::spawn_blocking(move || {
                        input::background_mouse_scroll_at(x, y, delta_x, delta_y)
                    })
                    .await
                    .map_err(|e| CoreError::Hook(format!("background_scroll join error: {e}")))?;
                    self.manager.disarm_safety_hook();
                    self.manager
                        .arbiter()
                        .set_agent_state(&agent_id, InteractionState::Idle)
                        .await;
                    scroll_res?;
                } else {
                    let scroll_res =
                        tokio::task::spawn_blocking(move || input::mouse_scroll(delta_x, delta_y))
                            .await
                            .map_err(|e| {
                                CoreError::Hook(format!("mouse_scroll join error: {e}"))
                            })?;
                    self.manager.disarm_safety_hook();
                    self.manager
                        .arbiter()
                        .set_agent_state(&agent_id, InteractionState::Idle)
                        .await;
                    scroll_res?;
                }

                Ok(ToolOutput {
                    ok: true,
                    value: json!({
                        "delta_x": delta_x,
                        "delta_y": delta_y,
                        "physical_cursor_untouched": true
                    }),
                })
            }
            _ => Err(CoreError::CapabilityNotFound(format!(
                "unknown interaction tool: {tool_name}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::EventBus;
    use fero_protocol::interaction::InteractionConfig;

    #[tokio::test]
    async fn claim_identity_updates_roster_cursor_and_annotation_events() {
        let bus = EventBus::memory_only();
        let mut rx = bus.subscribe();
        let cfg = InteractionConfig {
            enabled: true,
            default_mode: InteractionMode::Guide,
            ..InteractionConfig::default()
        };
        let manager = InteractionManager::new(cfg, bus);
        let provider = InteractionProvider::new(manager.clone());

        // Seed a cursor position for agent-a before claiming identity.
        manager
            .arbiter()
            .record_cursor_position("agent-a", 120.0, 240.0);

        let claim_out = provider
            .execute(
                "fi_claim_identity",
                &json!({
                    "agent_id": "agent-a",
                    "name": "Scout",
                    "short_role": "Inspector"
                }),
                Path::new("."),
            )
            .await
            .expect("fi_claim_identity");
        assert!(claim_out.ok);

        let ann_out = provider
            .execute(
                "fi_annotate",
                &json!({
                    "agent_id": "agent-a",
                    "x": 10.0,
                    "y": 20.0,
                    "width": 100.0,
                    "height": 40.0,
                    "kind": "callout",
                    "label": "Click here"
                }),
                Path::new("."),
            )
            .await
            .expect("fi_annotate");
        assert!(ann_out.ok);

        let mut saw_roster = false;
        let mut saw_cursor = false;
        let mut saw_annotation = false;
        while let Ok(env) = rx.try_recv() {
            match env.event {
                DaemonEvent::InteractionRosterUpdated { agents } => {
                    if let Some(a) = agents.iter().find(|a| a.agent_id == "agent-a") {
                        if a.display_name == "Scout" && a.short_role.as_deref() == Some("Inspector")
                        {
                            saw_roster = true;
                        }
                    }
                }
                DaemonEvent::InteractionCursorUpdate {
                    agent_id,
                    display_name,
                    color_hex,
                    ..
                } => {
                    if agent_id == "agent-a" && display_name == "Scout" && !color_hex.is_empty() {
                        saw_cursor = true;
                    }
                }
                DaemonEvent::InteractionAnnotationUpsert {
                    agent_id,
                    display_name,
                    color_hex,
                    accent_color,
                    ..
                } if agent_id == "agent-a"
                    && display_name == "Scout"
                    && !color_hex.is_empty()
                    && color_hex == accent_color =>
                {
                    saw_annotation = true;
                }
                _ => {}
            }
        }
        assert!(saw_roster, "expected InteractionRosterUpdated");
        assert!(saw_cursor, "expected InteractionCursorUpdate");
        assert!(saw_annotation, "expected InteractionAnnotationUpsert");
    }
}
