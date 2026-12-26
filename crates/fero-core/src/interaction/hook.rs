//! Low-level Windows input safety hook (`WH_MOUSE_LL` + `WH_KEYBOARD_LL`) that
//! detects real human input while ignoring Fero's own `SendInput` (`LLMHF_INJECTED` /
//! `LLKHF_INJECTED`) events, triggering immediate emergency takeover.

use std::sync::Arc;

use fero_protocol::interaction::EmergencyTakeoverReason;

/// Pure classification helper for low-level keyboard events.
/// Ignores injected events (`is_injected == true`), detects double-`Esc` within 400ms,
/// and classifies other real key presses as `UserKeyPress`.
pub fn classify_key_event(
    vk_code: u32,
    is_injected: bool,
    now_ms: u64,
    last_esc_ms: &mut u64,
) -> Option<EmergencyTakeoverReason> {
    if is_injected {
        return None;
    }
    const VK_ESCAPE_CODE: u32 = 0x1B;
    if vk_code == VK_ESCAPE_CODE {
        let prev = *last_esc_ms;
        *last_esc_ms = now_ms;
        if prev > 0 && now_ms.saturating_sub(prev) <= 400 {
            return Some(EmergencyTakeoverReason::DoubleEsc);
        }
        return Some(EmergencyTakeoverReason::UserKeyPress);
    }
    Some(EmergencyTakeoverReason::UserKeyPress)
}

/// Pure classification helper for low-level mouse move events.
/// Ignores injected events and triggers `UserMouseMove` when displacement exceeds 15px.
pub fn classify_mouse_move(
    x: i32,
    y: i32,
    is_injected: bool,
    last_pos: &mut Option<(i32, i32)>,
) -> Option<EmergencyTakeoverReason> {
    if is_injected {
        return None;
    }
    if let Some((px, py)) = *last_pos {
        let dx = (x - px) as i64;
        let dy = (y - py) as i64;
        if dx * dx + dy * dy > 15 * 15 {
            *last_pos = Some((x, y));
            return Some(EmergencyTakeoverReason::UserMouseMove);
        }
        return None;
    }
    *last_pos = Some((x, y));
    None
}

#[cfg(windows)]
mod platform {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::thread::JoinHandle;
    use std::time::{SystemTime, UNIX_EPOCH};

    use fero_protocol::interaction::EmergencyTakeoverReason;
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW,
        GetWindowThreadProcessId, PostThreadMessageW, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, HHOOK, HWND_MESSAGE, KBDLLHOOKSTRUCT, KBDLLHOOKSTRUCT_FLAGS,
        LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL,
        WINDOW_EX_STYLE, WINDOW_STYLE, WM_KEYDOWN, WM_MOUSEMOVE, WM_QUIT, WM_SYSKEYDOWN,
    };

    use super::{classify_key_event, classify_mouse_move};

    type TakeoverCb = Arc<dyn Fn(EmergencyTakeoverReason) + Send + Sync>;

    struct HookSharedState {
        callback: Option<TakeoverCb>,
        last_mouse_pos: Option<(i32, i32)>,
        last_esc_ms: u64,
    }

    static SHARED: OnceLock<Mutex<HookSharedState>> = OnceLock::new();
    static TRIGGERED: AtomicBool = AtomicBool::new(false);

    fn shared() -> &'static Mutex<HookSharedState> {
        SHARED.get_or_init(|| {
            Mutex::new(HookSharedState {
                callback: None,
                last_mouse_pos: None,
                last_esc_ms: 0,
            })
        })
    }

    fn now_epoch_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    fn fire_takeover(reason: EmergencyTakeoverReason) {
        if TRIGGERED.swap(true, Ordering::SeqCst) {
            return;
        }
        let cb = shared().lock().ok().and_then(|g| g.callback.clone());
        if let Some(cb) = cb {
            cb(reason);
        }
    }

    unsafe extern "system" fn low_level_mouse_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code >= 0 && wparam.0 as u32 == WM_MOUSEMOVE {
            // SAFETY: When `code >= 0` in `WH_MOUSE_LL`, `lparam` points to a valid `MSLLHOOKSTRUCT`.
            let ms = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
            let injected = (ms.flags & LLMHF_INJECTED) != 0;
            if !injected {
                if let Ok(mut guard) = shared().lock() {
                    if let Some(reason) =
                        classify_mouse_move(ms.pt.x, ms.pt.y, false, &mut guard.last_mouse_pos)
                    {
                        drop(guard);
                        fire_takeover(reason);
                    }
                }
            }
        }
        // SAFETY: Forwarding to the next hook in the chain as required by Win32.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    unsafe extern "system" fn low_level_keyboard_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let msg = wparam.0 as u32;
        if code >= 0 && (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN) {
            // SAFETY: When `code >= 0` in `WH_KEYBOARD_LL`, `lparam` points to a valid `KBDLLHOOKSTRUCT`.
            let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let injected = (kb.flags & LLKHF_INJECTED) != KBDLLHOOKSTRUCT_FLAGS(0);
            if !injected {
                let now = now_epoch_ms();
                if let Ok(mut guard) = shared().lock() {
                    if let Some(reason) =
                        classify_key_event(kb.vkCode, false, now, &mut guard.last_esc_ms)
                    {
                        drop(guard);
                        fire_takeover(reason);
                    }
                }
            }
        }
        // SAFETY: Forwarding to the next hook in the chain as required by Win32.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    pub struct SafetyHookGuard {
        thread_id: Arc<AtomicU32>,
        handle: Option<JoinHandle<()>>,
    }

    impl SafetyHookGuard {
        pub fn install(on_takeover: TakeoverCb) -> Self {
            if let Ok(mut guard) = shared().lock() {
                guard.callback = Some(on_takeover);
                guard.last_mouse_pos = None;
                guard.last_esc_ms = 0;
            }
            TRIGGERED.store(false, Ordering::SeqCst);

            let thread_id = Arc::new(AtomicU32::new(0));
            let tid_clone = Arc::clone(&thread_id);

            let handle = std::thread::Builder::new()
                .name("fero-safety-hook".to_string())
                .spawn(move || {
                    // SAFETY: Creating a hidden message-only window on this thread so we can
                    // obtain its Win32 thread ID via `GetWindowThreadProcessId` without extra features.
                    let msg_hwnd: Option<HWND> = unsafe {
                        CreateWindowExW(
                            WINDOW_EX_STYLE(0),
                            w!("STATIC"),
                            w!("fero-safety-hook"),
                            WINDOW_STYLE(0),
                            0,
                            0,
                            0,
                            0,
                            Some(HWND_MESSAGE),
                            None,
                            None,
                            None,
                        )
                    }
                    .ok();

                    if let Some(hwnd) = msg_hwnd {
                        // SAFETY: `hwnd` is a valid window owned by the current thread.
                        let tid = unsafe { GetWindowThreadProcessId(hwnd, None) };
                        tid_clone.store(tid, Ordering::SeqCst);
                    }

                    // SAFETY: Installing low-level mouse and keyboard hooks on this message-loop thread.
                    let mouse_hook: Option<HHOOK> = unsafe {
                        SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), None, 0)
                    }
                    .ok();
                    let kbd_hook: Option<HHOOK> = unsafe {
                        SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), None, 0)
                    }
                    .ok();

                    let mut msg = MSG::default();
                    // SAFETY: Standard Win32 message pump for the hook thread; exits when `WM_QUIT` is posted.
                    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                        unsafe {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }

                    if let Some(h) = mouse_hook {
                        // SAFETY: Unhooking `mouse_hook` on the same thread that installed it.
                        unsafe {
                            let _ = UnhookWindowsHookEx(h);
                        }
                    }
                    if let Some(h) = kbd_hook {
                        // SAFETY: Unhooking `kbd_hook` on the same thread that installed it.
                        unsafe {
                            let _ = UnhookWindowsHookEx(h);
                        }
                    }
                    if let Some(hwnd) = msg_hwnd {
                        // SAFETY: Destroying the message-only window created on this thread.
                        unsafe {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                })
                .ok();

            Self { thread_id, handle }
        }
    }

    impl Drop for SafetyHookGuard {
        fn drop(&mut self) {
            if let Ok(mut guard) = shared().lock() {
                guard.callback = None;
            }
            let tid = self.thread_id.load(Ordering::SeqCst);
            if tid != 0 {
                // SAFETY: Posting `WM_QUIT` to our dedicated hook thread so `GetMessageW` returns 0.
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use std::sync::Arc;

    use fero_protocol::interaction::EmergencyTakeoverReason;

    pub struct SafetyHookGuard;

    impl SafetyHookGuard {
        pub fn install(_on_takeover: Arc<dyn Fn(EmergencyTakeoverReason) + Send + Sync>) -> Self {
            Self
        }
    }
}

pub use platform::SafetyHookGuard;

/// Install a `SafetyHookGuard` while `Autopilot` is actively driving desktop input.
pub fn install_safety_hook(
    on_takeover: Arc<dyn Fn(EmergencyTakeoverReason) + Send + Sync>,
) -> SafetyHookGuard {
    SafetyHookGuard::install(on_takeover)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injected_events_are_ignored() {
        let mut last_pos = Some((100, 100));
        assert_eq!(classify_mouse_move(200, 200, true, &mut last_pos), None);

        let mut last_esc = 0;
        assert_eq!(classify_key_event(0x41, true, 1000, &mut last_esc), None);
    }

    #[test]
    fn real_mouse_move_over_15px_and_double_esc_trigger() {
        let mut last_pos = None;
        assert_eq!(classify_mouse_move(100, 100, false, &mut last_pos), None);
        assert_eq!(classify_mouse_move(110, 105, false, &mut last_pos), None);
        assert_eq!(
            classify_mouse_move(120, 100, false, &mut last_pos),
            Some(EmergencyTakeoverReason::UserMouseMove)
        );

        let mut last_esc = 0;
        assert_eq!(
            classify_key_event(0x1B, false, 1000, &mut last_esc),
            Some(EmergencyTakeoverReason::UserKeyPress)
        );
        assert_eq!(
            classify_key_event(0x1B, false, 1250, &mut last_esc),
            Some(EmergencyTakeoverReason::DoubleEsc)
        );
    }
}
