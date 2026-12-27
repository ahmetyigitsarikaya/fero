//! Bezier cursor trajectory generation and Win32 `SendInput` keyboard/mouse synthesis.

use crate::error::{CoreError, Result};

/// Compute a smooth cubic Bezier cursor trajectory between `from` and `to`.
/// Step count scales between 12 and 25 based on `cursor_speed` (0.5..=2.0).
pub fn cubic_bezier_points(from: (f64, f64), to: (f64, f64), cursor_speed: f32) -> Vec<(f64, f64)> {
    let speed = cursor_speed.clamp(0.5, 2.0);
    // speed 0.5 -> 25 steps, speed 1.0 -> ~20 steps, speed 2.0 -> 12 steps
    let t_norm = (speed - 0.5) / 1.5;
    let steps = (25.0 - t_norm * 13.0).round().clamp(12.0, 25.0) as usize;

    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let dist = (dx * dx + dy * dy).sqrt();
    if dist < 1.0 {
        return vec![to];
    }

    // Gentle perpendicular arc offset proportional to distance (capped at 48px)
    let perp_x = -dy / dist;
    let perp_y = dx / dist;
    let arc = (dist * 0.12).min(48.0);

    let p0 = from;
    let p1 = (
        from.0 + dx * 0.30 + perp_x * arc,
        from.1 + dy * 0.30 + perp_y * arc,
    );
    let p2 = (
        from.0 + dx * 0.72 + perp_x * (arc * 0.45),
        from.1 + dy * 0.72 + perp_y * (arc * 0.45),
    );
    let p3 = to;

    let mut pts = Vec::with_capacity(steps);
    for i in 1..=steps {
        let t = i as f64 / steps as f64;
        let u = 1.0 - t;
        let x =
            u * u * u * p0.0 + 3.0 * u * u * t * p1.0 + 3.0 * u * t * t * p2.0 + t * t * t * p3.0;
        let y =
            u * u * u * p0.1 + 3.0 * u * u * t * p1.1 + 3.0 * u * t * t * p2.1 + t * t * t * p3.1;
        pts.push((x, y));
    }
    pts
}

#[cfg(windows)]
pub fn get_cursor_position() -> Result<(f64, f64)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let mut pt = POINT::default();
    // SAFETY: `pt` is a valid mutable `POINT` pointer.
    unsafe { GetCursorPos(&mut pt) }
        .map_err(|e| CoreError::Hook(format!("GetCursorPos failed: {e}")))?;
    Ok((pt.x as f64, pt.y as f64))
}

#[cfg(not(windows))]
pub fn get_cursor_position() -> Result<(f64, f64)> {
    Ok((0.0, 0.0))
}

#[cfg(windows)]
pub fn move_mouse_abs(x: f64, y: f64) -> Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE,
        MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    // SAFETY: `GetSystemMetrics` is safe for standard virtual screen metric queries.
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) } as f64;
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) } as f64;
    let mut vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) } as f64;
    let mut vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) } as f64;
    if vw <= 1.0 || vh <= 1.0 {
        vw = (unsafe { GetSystemMetrics(SM_CXSCREEN) } as f64).max(2.0);
        vh = (unsafe { GetSystemMetrics(SM_CYSCREEN) } as f64).max(2.0);
    }

    let norm_x = (((x - vx) * 65535.0) / (vw - 1.0).max(1.0))
        .round()
        .clamp(0.0, 65535.0) as i32;
    let norm_y = (((y - vy) * 65535.0) / (vh - 1.0).max(1.0))
        .round()
        .clamp(0.0, 65535.0) as i32;

    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: norm_x,
                dy: norm_y,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };

    // SAFETY: Passing a valid single-element `INPUT` slice with exact struct size.
    let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
    if sent == 0 {
        return Err(CoreError::Hook("SendInput(mouse move) failed".into()));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn move_mouse_abs(_x: f64, _y: f64) -> Result<()> {
    Err(CoreError::CapabilityNotFound(
        "desktop mouse input is only supported on Windows".into(),
    ))
}

#[cfg(windows)]
pub fn mouse_click(button: &str, click_count: u32) -> Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
        MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
        MOUSEINPUT,
    };

    let (down_flag, up_flag) = match button.trim().to_ascii_lowercase().as_str() {
        "right" => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        "middle" => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
        _ => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
    };

    let count = click_count.clamp(1, 3);
    let mut inputs = Vec::with_capacity((count * 2) as usize);
    for _ in 0..count {
        inputs.push(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dwFlags: down_flag,
                    ..Default::default()
                },
            },
        });
        inputs.push(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dwFlags: up_flag,
                    ..Default::default()
                },
            },
        });
    }

    // SAFETY: Passing a valid `INPUT` slice with exact struct size.
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent == 0 {
        return Err(CoreError::Hook("SendInput(mouse click) failed".into()));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn mouse_click(_button: &str, _click_count: u32) -> Result<()> {
    Err(CoreError::CapabilityNotFound(
        "desktop mouse input is only supported on Windows".into(),
    ))
}

#[cfg(windows)]
pub fn mouse_scroll(delta_x: i32, delta_y: i32) -> Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_WHEEL, MOUSEINPUT,
    };

    let mut inputs = Vec::new();
    if delta_y != 0 {
        inputs.push(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    // Win32 WHEEL_DELTA is 120; positive scrolls up, negative scrolls down.
                    mouseData: delta_y as u32,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    ..Default::default()
                },
            },
        });
    }
    if delta_x != 0 {
        inputs.push(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    mouseData: delta_x as u32,
                    dwFlags: MOUSEEVENTF_HWHEEL,
                    ..Default::default()
                },
            },
        });
    }
    if inputs.is_empty() {
        return Ok(());
    }

    // SAFETY: Passing a valid `INPUT` slice with exact struct size.
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent == 0 {
        return Err(CoreError::Hook("SendInput(mouse scroll) failed".into()));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn mouse_scroll(_delta_x: i32, _delta_y: i32) -> Result<()> {
    Err(CoreError::CapabilityNotFound(
        "desktop mouse scroll is only supported on Windows".into(),
    ))
}

#[cfg(windows)]
pub fn type_unicode_text(text: &str) -> Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    };

    if text.is_empty() {
        return Ok(());
    }

    let utf16: Vec<u16> = text.encode_utf16().collect();
    let mut inputs = Vec::with_capacity(utf16.len() * 2);
    for code in utf16 {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wScan: code,
                    dwFlags: KEYEVENTF_UNICODE,
                    ..Default::default()
                },
            },
        });
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wScan: code,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        });
    }

    // SAFETY: Passing a valid `INPUT` slice with exact struct size.
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent == 0 {
        return Err(CoreError::Hook("SendInput(unicode text) failed".into()));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn type_unicode_text(_text: &str) -> Result<()> {
    Err(CoreError::CapabilityNotFound(
        "desktop keyboard input is only supported on Windows".into(),
    ))
}

#[cfg(windows)]
fn resolve_virtual_key(
    key: &str,
) -> Option<windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F10,
        VK_F11, VK_F12, VK_F2, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_HOME, VK_INSERT,
        VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
        VK_TAB, VK_UP,
    };

    let k = key.trim().to_ascii_lowercase();
    let vk = match k.as_str() {
        "ctrl" | "control" => VK_CONTROL,
        "alt" | "menu" => VK_MENU,
        "shift" => VK_SHIFT,
        "win" | "meta" | "super" | "cmd" => VK_LWIN,
        "enter" | "return" => VK_RETURN,
        "esc" | "escape" => VK_ESCAPE,
        "tab" => VK_TAB,
        "space" | " " => VK_SPACE,
        "backspace" | "bksp" => VK_BACK,
        "delete" | "del" => VK_DELETE,
        "insert" | "ins" => VK_INSERT,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" | "pgup" => VK_PRIOR,
        "pagedown" | "pgdn" => VK_NEXT,
        "up" | "arrowup" => VK_UP,
        "down" | "arrowdown" => VK_DOWN,
        "left" | "arrowleft" => VK_LEFT,
        "right" | "arrowright" => VK_RIGHT,
        "f1" => VK_F1,
        "f2" => VK_F2,
        "f3" => VK_F3,
        "f4" => VK_F4,
        "f5" => VK_F5,
        "f6" => VK_F6,
        "f7" => VK_F7,
        "f8" => VK_F8,
        "f9" => VK_F9,
        "f10" => VK_F10,
        "f11" => VK_F11,
        "f12" => VK_F12,
        _ => {
            let mut chars = k.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                if ch.is_ascii_alphanumeric() {
                    VIRTUAL_KEY(ch.to_ascii_uppercase() as u16)
                } else {
                    return None;
                }
            } else {
                return None;
            }
        }
    };
    Some(vk)
}

#[cfg(windows)]
pub fn press_hotkey(keys: &[String]) -> Result<()> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    };

    if keys.is_empty() {
        return Err(CoreError::InvalidParams(
            "hotkey requires at least one key".into(),
        ));
    }

    let mut vks = Vec::with_capacity(keys.len());
    for k in keys {
        let vk = resolve_virtual_key(k)
            .ok_or_else(|| CoreError::InvalidParams(format!("unknown key: {k}")))?;
        vks.push(vk);
    }

    let mut inputs = Vec::with_capacity(vks.len() * 2);
    for &vk in &vks {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: KEYBD_EVENT_FLAGS(0),
                    ..Default::default()
                },
            },
        });
    }
    for &vk in vks.iter().rev() {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        });
    }

    // SAFETY: Passing a valid `INPUT` slice with exact struct size.
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent == 0 {
        return Err(CoreError::Hook("SendInput(hotkey) failed".into()));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn press_hotkey(_keys: &[String]) -> Result<()> {
    Err(CoreError::CapabilityNotFound(
        "desktop hotkey input is only supported on Windows".into(),
    ))
}

/// Resolve the target window handle (`HWND` as `isize`) at screen coordinates `(x, y)`
/// without moving or hijacking the user's physical mouse cursor.
#[cfg(windows)]
pub fn window_at_point(x: f64, y: f64) -> Option<isize> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::WindowFromPoint;

    let pt = POINT {
        x: x.round() as i32,
        y: y.round() as i32,
    };
    // SAFETY: `WindowFromPoint` accepts a `POINT` by value and returns a nullable `HWND`.
    let hwnd = unsafe { WindowFromPoint(pt) };
    if hwnd.0.is_null() {
        None
    } else {
        Some(hwnd.0 as isize)
    }
}

#[cfg(not(windows))]
pub fn window_at_point(_x: f64, _y: f64) -> Option<isize> {
    None
}

/// Click at screen coordinates `(x, y)` without moving the user's physical mouse cursor:
/// 1. For left single-clicks, tries UIA `InvokePattern` / `TogglePattern` / `SelectionItemPattern`
///    first (works across modern WebView2, Electron, Chrome, UWP, WPF, and Win32 controls).
/// 2. Resolves the deepest child `HWND` via `WindowFromPoint` + `RealChildWindowFromPoint`
///    and posts `WM_MOUSEMOVE` + button down/up messages directly to that control.
#[cfg(windows)]
pub fn background_mouse_click_at(
    x: f64,
    y: f64,
    button: &str,
    click_count: u32,
) -> Result<Option<isize>> {
    use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::UI::WindowsAndMessaging::{
        PostMessageW, RealChildWindowFromPoint, WindowFromPoint, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
    };

    let screen_pt = POINT {
        x: x.round() as i32,
        y: y.round() as i32,
    };
    // SAFETY: `WindowFromPoint` is safe for any screen coordinate.
    let mut hwnd = unsafe { WindowFromPoint(screen_pt) };
    if hwnd.0.is_null() {
        return Err(CoreError::Hook(format!(
            "no target window found at ({}, {})",
            screen_pt.x, screen_pt.y
        )));
    }

    // Walk down to the deepest real child control (e.g., an inner Button or Edit control).
    for _ in 0..8 {
        let mut child_pt = screen_pt;
        // SAFETY: `hwnd` is non-null and `child_pt` is valid.
        let _ = unsafe { ScreenToClient(hwnd, &mut child_pt) };
        // SAFETY: `RealChildWindowFromPoint` safely resolves the child HWND at client coords.
        let child = unsafe { RealChildWindowFromPoint(hwnd, child_pt) };
        if child.0.is_null() || child == hwnd {
            break;
        }
        hwnd = child;
    }

    let is_left_single = button.trim().eq_ignore_ascii_case("left") && click_count <= 1;
    if is_left_single && matches!(super::uia::invoke_element_at_point(x, y), Ok(true)) {
        return Ok(Some(hwnd.0 as isize));
    }

    let mut client_pt = screen_pt;
    // SAFETY: `client_pt` is a valid mutable `POINT` and `hwnd` is non-null.
    let _ = unsafe { ScreenToClient(hwnd, &mut client_pt) };
    let lparam = LPARAM((((client_pt.y & 0xffff) << 16) | (client_pt.x & 0xffff)) as isize);

    let (down_msg, up_msg, down_wparam) = match button.trim().to_ascii_lowercase().as_str() {
        "right" => (WM_RBUTTONDOWN, WM_RBUTTONUP, WPARAM(0x0002)),
        "middle" => (WM_MBUTTONDOWN, WM_MBUTTONUP, WPARAM(0x0010)),
        _ => (WM_LBUTTONDOWN, WM_LBUTTONUP, WPARAM(0x0001)),
    };

    let count = click_count.clamp(1, 3);
    for _ in 0..count {
        // SAFETY: Posting standard mouse messages to the resolved target child `HWND`.
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_MOUSEMOVE, WPARAM(0), lparam);
            PostMessageW(Some(hwnd), down_msg, down_wparam, lparam)
                .map_err(|e| CoreError::Hook(format!("PostMessageW(mouse down) failed: {e}")))?;
            PostMessageW(Some(hwnd), up_msg, WPARAM(0), lparam)
                .map_err(|e| CoreError::Hook(format!("PostMessageW(mouse up) failed: {e}")))?;
        }
    }

    Ok(Some(hwnd.0 as isize))
}

#[cfg(not(windows))]
pub fn background_mouse_click_at(
    _x: f64,
    _y: f64,
    _button: &str,
    _click_count: u32,
) -> Result<Option<isize>> {
    Err(CoreError::CapabilityNotFound(
        "desktop mouse input is only supported on Windows".into(),
    ))
}

/// Scroll at screen coordinates `(x, y)` via `PostMessageW(WM_MOUSEWHEEL / WM_MOUSEHWHEEL)`
/// without moving the user's physical mouse cursor.
#[cfg(windows)]
pub fn background_mouse_scroll_at(x: f64, y: f64, delta_x: i32, delta_y: i32) -> Result<()> {
    use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        PostMessageW, WindowFromPoint, WM_MOUSEHWHEEL, WM_MOUSEWHEEL,
    };

    let screen_pt = POINT {
        x: x.round() as i32,
        y: y.round() as i32,
    };
    // SAFETY: `WindowFromPoint` is safe for any screen coordinate.
    let hwnd = unsafe { WindowFromPoint(screen_pt) };
    if hwnd.0.is_null() {
        return Err(CoreError::Hook(format!(
            "no target window found for scroll at ({}, {})",
            screen_pt.x, screen_pt.y
        )));
    }

    let lparam = LPARAM((((screen_pt.y & 0xffff) << 16) | (screen_pt.x & 0xffff)) as isize);
    if delta_y != 0 {
        let wparam = WPARAM((((delta_y as i16) as u16) as usize) << 16);
        // SAFETY: Posting standard `WM_MOUSEWHEEL` message to resolved `HWND`.
        unsafe { PostMessageW(Some(hwnd), WM_MOUSEWHEEL, wparam, lparam) }
            .map_err(|e| CoreError::Hook(format!("PostMessageW(WM_MOUSEWHEEL) failed: {e}")))?;
    }
    if delta_x != 0 {
        let wparam = WPARAM((((delta_x as i16) as u16) as usize) << 16);
        // SAFETY: Posting standard `WM_MOUSEHWHEEL` message to resolved `HWND`.
        unsafe { PostMessageW(Some(hwnd), WM_MOUSEHWHEEL, wparam, lparam) }
            .map_err(|e| CoreError::Hook(format!("PostMessageW(WM_MOUSEHWHEEL) failed: {e}")))?;
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn background_mouse_scroll_at(_x: f64, _y: f64, _delta_x: i32, _delta_y: i32) -> Result<()> {
    Err(CoreError::CapabilityNotFound(
        "desktop mouse scroll is only supported on Windows".into(),
    ))
}

/// Post UTF-16 `WM_CHAR` messages (plus optional `VK_RETURN`) directly to `hwnd_raw`
/// so multiple agents can type into separate windows without stealing OS focus.
#[cfg(windows)]
pub fn background_type_to_hwnd(hwnd_raw: isize, text: &str, press_enter: bool) -> Result<()> {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CHAR, WM_KEYDOWN, WM_KEYUP};

    let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
    if hwnd.0.is_null() {
        return Err(CoreError::Hook("invalid target HWND for typing".into()));
    }

    for code in text.encode_utf16() {
        // SAFETY: Posting `WM_CHAR` to a valid target `HWND`.
        unsafe { PostMessageW(Some(hwnd), WM_CHAR, WPARAM(code as usize), LPARAM(0)) }
            .map_err(|e| CoreError::Hook(format!("PostMessageW(WM_CHAR) failed: {e}")))?;
    }

    if press_enter {
        let vk = WPARAM(VK_RETURN.0 as usize);
        // SAFETY: Posting `VK_RETURN` keydown/keyup to a valid target `HWND`.
        unsafe {
            PostMessageW(Some(hwnd), WM_KEYDOWN, vk, LPARAM(0)).map_err(|e| {
                CoreError::Hook(format!("PostMessageW(VK_RETURN down) failed: {e}"))
            })?;
            PostMessageW(Some(hwnd), WM_KEYUP, vk, LPARAM(0))
                .map_err(|e| CoreError::Hook(format!("PostMessageW(VK_RETURN up) failed: {e}")))?;
        }
    }

    Ok(())
}

#[cfg(not(windows))]
pub fn background_type_to_hwnd(_hwnd_raw: isize, _text: &str, _press_enter: bool) -> Result<()> {
    Err(CoreError::CapabilityNotFound(
        "desktop keyboard input is only supported on Windows".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_bezier_points_scales_steps_with_speed() {
        let slow = cubic_bezier_points((0.0, 0.0), (500.0, 300.0), 0.5);
        let normal = cubic_bezier_points((0.0, 0.0), (500.0, 300.0), 1.0);
        let fast = cubic_bezier_points((0.0, 0.0), (500.0, 300.0), 2.0);

        assert_eq!(slow.len(), 25);
        assert!((12..=25).contains(&normal.len()));
        assert_eq!(fast.len(), 12);
        assert_eq!(fast.last().copied(), Some((500.0, 300.0)));
    }

    #[cfg(windows)]
    #[test]
    fn live_background_click_triggers_win32_button_without_moving_physical_cursor() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{mpsc, Arc};
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetWindowRect,
            PeekMessageW, RegisterClassW, ShowWindow, TranslateMessage, BS_PUSHBUTTON, MSG,
            PM_REMOVE, SW_SHOWNOACTIVATE, WM_COMMAND, WNDCLASSW, WS_CHILD, WS_POPUP, WS_VISIBLE,
        };

        static CLICKED: AtomicBool = AtomicBool::new(false);
        CLICKED.store(false, Ordering::SeqCst);

        unsafe extern "system" fn wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            if msg == WM_COMMAND && ((wparam.0 >> 16) & 0xffff) == 0 && (wparam.0 & 0xffff) == 101 {
                CLICKED.store(true, Ordering::SeqCst);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }

        let (tx, rx) = mpsc::channel::<(f64, f64)>();
        let done = Arc::new(AtomicBool::new(false));
        let done_thread = Arc::clone(&done);

        let handle = std::thread::spawn(move || {
            let class_name: Vec<u16> = "FeroBgClickTestClass\0".encode_utf16().collect();
            let title: Vec<u16> = "FeroBgClickTest\0".encode_utf16().collect();
            let btn_cls: Vec<u16> = "BUTTON\0".encode_utf16().collect();
            let btn_txt: Vec<u16> = "ClickMe\0".encode_utf16().collect();

            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            unsafe {
                RegisterClassW(&wc);
                let parent = CreateWindowExW(
                    Default::default(),
                    PCWSTR(class_name.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    WS_POPUP | WS_VISIBLE,
                    220,
                    220,
                    240,
                    120,
                    None,
                    None,
                    None,
                    None,
                )
                .expect("create test window");
                let btn = CreateWindowExW(
                    Default::default(),
                    PCWSTR(btn_cls.as_ptr()),
                    PCWSTR(btn_txt.as_ptr()),
                    WS_CHILD
                        | WS_VISIBLE
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            BS_PUSHBUTTON as u32,
                        ),
                    20,
                    20,
                    180,
                    50,
                    Some(parent),
                    Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                        101 as *mut _,
                    )),
                    None,
                    None,
                )
                .expect("create test button");
                let _ = ShowWindow(parent, SW_SHOWNOACTIVATE);

                let mut rect = RECT::default();
                let _ = GetWindowRect(btn, &mut rect);
                let cx = (rect.left + rect.right) as f64 / 2.0;
                let cy = (rect.top + rect.bottom) as f64 / 2.0;
                let _ = tx.send((cx, cy));

                let mut msg = MSG::default();
                while !done_thread.load(Ordering::SeqCst) {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                let _ = DestroyWindow(parent);
            }
        });

        let (bx, by) = rx.recv().expect("button coords");
        std::thread::sleep(std::time::Duration::from_millis(80));
        let before_pos = get_cursor_position().expect("cursor before");
        background_mouse_click_at(bx, by, "left", 1).expect("background click");

        for _ in 0..40 {
            if CLICKED.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        let after_pos = get_cursor_position().expect("cursor after");
        done.store(true, Ordering::SeqCst);
        let _ = handle.join();

        assert!(
            CLICKED.load(Ordering::SeqCst),
            "background_mouse_click_at must trigger real Win32 button click"
        );
        if (before_pos.0 - bx).abs() > 25.0 || (before_pos.1 - by).abs() > 25.0 {
            assert!(
                (after_pos.0 - bx).abs() > 10.0 || (after_pos.1 - by).abs() > 10.0,
                "physical mouse cursor must not warp to target button ({bx}, {by}): after={after_pos:?}"
            );
        }
    }
}
