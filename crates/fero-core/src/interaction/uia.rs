//! Windows UI Automation (primary zero-vision path) for inspecting desktop windows and controls.

use fero_protocol::interaction::InteractionRect;
use serde::{Deserialize, Serialize};

use crate::error::Result;

/// Metadata for a visible top-level desktop window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub title: String,
    pub process_name: String,
    pub hwnd: isize,
    pub bounds: InteractionRect,
    pub active: bool,
}

/// Interactive UI Automation element discovered in a target window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiaElement {
    pub id: String,
    pub role: String,
    pub name: String,
    pub value_snippet: String,
    pub bounds: InteractionRect,
    pub enabled: bool,
}

/// Truncate a string to at most `max_chars` Unicode scalar values.
fn truncate_chars(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Format inspected window and UI elements into a compact, low-token summary for LLM context.
pub fn format_uia_compact(window: Option<&WindowInfo>, elements: &[UiaElement]) -> String {
    let mut lines = Vec::with_capacity(elements.len() + 2);
    if let Some(w) = window {
        lines.push(format!(
            "WINDOW \"{}\" ({}) [{:.0},{:.0} {:.0}x{:.0}]{}",
            w.title,
            w.process_name,
            w.bounds.x,
            w.bounds.y,
            w.bounds.width,
            w.bounds.height,
            if w.active { " [ACTIVE]" } else { "" }
        ));
    } else {
        lines.push("WINDOW <none>".to_string());
    }

    for el in elements {
        let disabled = if el.enabled { "" } else { " [disabled]" };
        let val = if el.value_snippet.is_empty() {
            String::new()
        } else {
            format!(" val=\"{}\"", el.value_snippet)
        };
        lines.push(format!(
            "{} {} \"{}\" [{:.0},{:.0} {:.0}x{:.0}]{}{}",
            el.id,
            el.role,
            el.name,
            el.bounds.x,
            el.bounds.y,
            el.bounds.width,
            el.bounds.height,
            val,
            disabled
        ));
    }

    lines.join("\n")
}

/// List visible, non-zero-sized top-level desktop windows.
#[cfg(windows)]
pub fn list_windows() -> Result<Vec<WindowInfo>> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible,
    };

    struct EnumState {
        fg_hwnd: isize,
        windows: Vec<WindowInfo>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to a valid `EnumState` on the stack of `list_windows`
        // for the synchronous duration of `EnumWindows`.
        let state = unsafe { &mut *(lparam.0 as *mut EnumState) };

        // SAFETY: `IsWindowVisible` is safe to call on any `HWND` from `EnumWindows`.
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL(1);
        }

        // SAFETY: `GetWindowTextLengthW` is safe on a valid `HWND`.
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return BOOL(1);
        }

        let mut buf = vec![0u16; (len as usize) + 1];
        // SAFETY: `buf` has capacity `len + 1` UTF-16 code units.
        let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if copied <= 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&buf[..copied as usize])
            .trim()
            .to_string();
        if title.is_empty() {
            return BOOL(1);
        }

        let mut rect = RECT::default();
        // SAFETY: `rect` is a valid mutable `RECT` pointer.
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return BOOL(1);
        }
        let width = (rect.right - rect.left) as f64;
        let height = (rect.bottom - rect.top) as f64;
        // Skip zero-size or minimized/cloaked offscreen sentinel windows.
        if width <= 0.0 || height <= 0.0 || (rect.left <= -32000 && rect.top <= -32000) {
            return BOOL(1);
        }

        let mut pid: u32 = 0;
        // SAFETY: `pid` is a valid mutable `u32` pointer.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }

        let hwnd_val = hwnd.0 as isize;
        state.windows.push(WindowInfo {
            title,
            process_name: format!("pid:{pid}"),
            hwnd: hwnd_val,
            bounds: InteractionRect {
                x: rect.left as f64,
                y: rect.top as f64,
                width,
                height,
            },
            active: hwnd_val == state.fg_hwnd,
        });

        BOOL(1)
    }

    // SAFETY: `GetForegroundWindow` has no preconditions and returns the active window or null.
    let fg = unsafe { GetForegroundWindow() };
    let mut state = EnumState {
        fg_hwnd: fg.0 as isize,
        windows: Vec::new(),
    };

    let lparam = LPARAM((&mut state as *mut EnumState) as isize);
    // SAFETY: `enum_cb` and `lparam` are valid for the synchronous `EnumWindows` call.
    let _ = unsafe { EnumWindows(Some(enum_cb), lparam) };

    Ok(state.windows)
}

#[cfg(not(windows))]
pub fn list_windows() -> Result<Vec<WindowInfo>> {
    Ok(Vec::new())
}

/// Inspect visible interactive UI Automation controls in the matched (or foreground) window.
#[cfg(windows)]
pub fn inspect_ui(
    window_title: Option<&str>,
    max_elements: usize,
) -> Result<(Option<WindowInfo>, Vec<UiaElement>)> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationValuePattern, TreeScope_Descendants,
        UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId,
        UIA_EditControlTypeId, UIA_HyperlinkControlTypeId, UIA_ListItemControlTypeId,
        UIA_MenuItemControlTypeId, UIA_RadioButtonControlTypeId, UIA_TabItemControlTypeId,
        UIA_ValuePatternId,
    };

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Paired with a successful `CoInitializeEx` on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    let limit = max_elements.clamp(10, 80);
    let windows = list_windows()?;
    let target = if let Some(filter) = window_title.map(str::trim).filter(|s| !s.is_empty()) {
        let needle = filter.to_lowercase();
        windows
            .into_iter()
            .find(|w| w.title.to_lowercase().contains(&needle))
    } else {
        windows
            .iter()
            .find(|w| w.active)
            .cloned()
            .or_else(|| windows.into_iter().next())
    };

    let Some(win) = target else {
        return Ok((None, Vec::new()));
    };

    // SAFETY: Initializing COM in multithreaded apartment mode on the current thread.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let _com_guard = ComGuard(hr.is_ok());

    // SAFETY: `CUIAutomation` is a standard system COM class; `CoInitializeEx` succeeded or
    // the thread already had an apartment initialized.
    let automation: IUIAutomation = unsafe {
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
    }
    .map_err(|e| crate::error::CoreError::Hook(format!("failed to create IUIAutomation: {e}")))?;

    let hwnd = HWND(win.hwnd as *mut core::ffi::c_void);
    // SAFETY: `hwnd` was obtained from `EnumWindows` and `automation` is a valid COM object.
    let root = unsafe { automation.ElementFromHandle(hwnd) }
        .map_err(|e| crate::error::CoreError::Hook(format!("UIA ElementFromHandle failed: {e}")))?;

    // SAFETY: Creating a true condition on `IUIAutomation`.
    let true_cond = unsafe { automation.CreateTrueCondition() }.map_err(|e| {
        crate::error::CoreError::Hook(format!("UIA CreateTrueCondition failed: {e}"))
    })?;

    // SAFETY: `root` and `true_cond` are valid UIA COM interfaces.
    let arr = unsafe { root.FindAll(TreeScope_Descendants, &true_cond) }
        .map_err(|e| crate::error::CoreError::Hook(format!("UIA FindAll failed: {e}")))?;

    // SAFETY: `arr` is a valid `IUIAutomationElementArray`.
    let count = unsafe { arr.Length() }.unwrap_or(0).max(0) as usize;
    let mut elements = Vec::with_capacity(limit.min(count));

    for i in 0..count {
        if elements.len() >= limit {
            break;
        }
        // SAFETY: `i < count` within `IUIAutomationElementArray`.
        let Ok(elem) = (unsafe { arr.GetElement(i as i32) }) else {
            continue;
        };

        // SAFETY: Standard UIA property accessors on a valid `IUIAutomationElement`.
        let offscreen = unsafe { elem.CurrentIsOffscreen() }
            .map(|b| b.as_bool())
            .unwrap_or(false);
        if offscreen {
            continue;
        }

        // SAFETY: Reading control type ID from valid UIA element.
        let Ok(ctrl_type) = (unsafe { elem.CurrentControlType() }) else {
            continue;
        };

        let role = match ctrl_type {
            x if x == UIA_ButtonControlTypeId => "Button",
            x if x == UIA_EditControlTypeId => "Edit",
            x if x == UIA_MenuItemControlTypeId => "MenuItem",
            x if x == UIA_TabItemControlTypeId => "TabItem",
            x if x == UIA_ListItemControlTypeId => "ListItem",
            x if x == UIA_HyperlinkControlTypeId => "Hyperlink",
            x if x == UIA_CheckBoxControlTypeId => "CheckBox",
            x if x == UIA_ComboBoxControlTypeId => "ComboBox",
            x if x == UIA_RadioButtonControlTypeId => "RadioButton",
            _ => continue,
        };

        // SAFETY: Reading bounding rectangle from valid UIA element.
        let Ok(rect) = (unsafe { elem.CurrentBoundingRectangle() }) else {
            continue;
        };
        let w = (rect.right - rect.left) as f64;
        let h = (rect.bottom - rect.top) as f64;
        if w <= 0.0 || h <= 0.0 {
            continue;
        }

        // SAFETY: Reading name from valid UIA element.
        let name = unsafe { elem.CurrentName() }
            .map(|b| b.to_string())
            .unwrap_or_default();

        // SAFETY: Reading optional ValuePattern from valid UIA element.
        let value_snippet = unsafe {
            elem.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .ok()
                .and_then(|vp| vp.CurrentValue().ok())
                .map(|b| truncate_chars(&b.to_string(), 80))
                .unwrap_or_default()
        };

        // SAFETY: Reading enabled state from valid UIA element.
        let enabled = unsafe { elem.CurrentIsEnabled() }
            .map(|b| b.as_bool())
            .unwrap_or(true);

        let id = format!("e{}", elements.len() + 1);
        elements.push(UiaElement {
            id,
            role: role.to_string(),
            name: truncate_chars(&name, 80),
            value_snippet,
            bounds: InteractionRect {
                x: rect.left as f64,
                y: rect.top as f64,
                width: w,
                height: h,
            },
            enabled,
        });
    }

    Ok((Some(win), elements))
}

#[cfg(not(windows))]
pub fn inspect_ui(
    _window_title: Option<&str>,
    _max_elements: usize,
) -> Result<(Option<WindowInfo>, Vec<UiaElement>)> {
    Ok((None, Vec::new()))
}

/// Attempt to invoke, toggle, or select the UI Automation element at screen `(x, y)`
/// without moving the user's physical mouse cursor. Returns `Ok(true)` if a UIA pattern
/// executed, or `Ok(false)` if no actionable UIA pattern was available at `(x, y)`.
#[cfg(windows)]
pub fn invoke_element_at_point(x: f64, y: f64) -> Result<bool> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationExpandCollapsePattern,
        IUIAutomationInvokePattern, IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern,
        UIA_ExpandCollapsePatternId, UIA_InvokePatternId, UIA_SelectionItemPatternId,
        UIA_TogglePatternId,
    };

    // SAFETY: Initialize COM on this worker thread and uninitialize on scope exit if needed.
    let com_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Paired with `CoInitializeEx` on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }
    let _com_guard = ComGuard(com_hr.is_ok());

    // SAFETY: Creating standard `CUIAutomation` instance.
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.map_err(|e| {
            crate::error::CoreError::Hook(format!("CUIAutomation CoCreateInstance failed: {e}"))
        })?;

    let pt = POINT {
        x: x.round() as i32,
        y: y.round() as i32,
    };
    // SAFETY: `ElementFromPoint` queries the UIA tree at `(x, y)`.
    let Ok(elem) = (unsafe { automation.ElementFromPoint(pt) }) else {
        return Ok(false);
    };

    if let Ok(invoke) =
        unsafe { elem.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) }
    {
        if unsafe { invoke.Invoke() }.is_ok() {
            return Ok(true);
        }
    }

    if let Ok(toggle) =
        unsafe { elem.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) }
    {
        if unsafe { toggle.Toggle() }.is_ok() {
            return Ok(true);
        }
    }

    if let Ok(select) = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
    } {
        if unsafe { select.Select() }.is_ok() {
            return Ok(true);
        }
    }

    if let Ok(expand) = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
    } {
        if unsafe { expand.Expand() }.is_ok() {
            return Ok(true);
        }
    }

    Ok(false)
}

#[cfg(not(windows))]
pub fn invoke_element_at_point(_x: f64, _y: f64) -> Result<bool> {
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uia_element_serialization_and_compact_format() {
        let win = WindowInfo {
            title: "Notepad".to_string(),
            process_name: "pid:1234".to_string(),
            hwnd: 42,
            bounds: InteractionRect {
                x: 0.0,
                y: 0.0,
                width: 1024.0,
                height: 768.0,
            },
            active: true,
        };
        let elements = vec![
            UiaElement {
                id: "e1".to_string(),
                role: "Button".to_string(),
                name: "Save".to_string(),
                value_snippet: String::new(),
                bounds: InteractionRect {
                    x: 10.0,
                    y: 20.0,
                    width: 80.0,
                    height: 30.0,
                },
                enabled: true,
            },
            UiaElement {
                id: "e2".to_string(),
                role: "Edit".to_string(),
                name: "Filename".to_string(),
                value_snippet: "notes.txt".to_string(),
                bounds: InteractionRect {
                    x: 100.0,
                    y: 20.0,
                    width: 220.0,
                    height: 28.0,
                },
                enabled: true,
            },
        ];

        let json = serde_json::to_string(&elements).expect("serialize UiaElement");
        let back: Vec<UiaElement> = serde_json::from_str(&json).expect("deserialize UiaElement");
        assert_eq!(back[0].id, "e1");
        assert_eq!(back[1].id, "e2");

        let compact = format_uia_compact(Some(&win), &elements);
        assert!(compact.contains("WINDOW \"Notepad\""));
        assert!(compact.contains("[ACTIVE]"));
        assert!(compact.contains("e1 Button \"Save\""));
        assert!(compact.contains("e2 Edit \"Filename\""));
        assert!(compact.contains("val=\"notes.txt\""));
    }
}
