//! Windows window activator using Win32 `EnumWindows` prioritizing exact PID matches over
//! title-substring fallbacks, followed by `ShowWindow` and `SetForegroundWindow`
//! (DESIGN.md Section 7.3).

use deepdeep_core::types::FocusResult;
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    SetForegroundWindow, ShowWindow, SW_RESTORE,
};

use crate::window_focus::FocusTarget;

struct SearchState {
    target_pid: Option<u32>,
    hints: Vec<String>,
    pid_matched_hwnd: HWND,
    title_fallback_hwnd: HWND,
}

pub fn focus(target: &FocusTarget) -> FocusResult {
    let mut state = SearchState {
        target_pid: target.source_pid,
        hints: target
            .title_hints()
            .into_iter()
            .map(|h| h.to_ascii_lowercase())
            .collect(),
        pid_matched_hwnd: std::ptr::null_mut(),
        title_fallback_hwnd: std::ptr::null_mut(),
    };

    unsafe {
        EnumWindows(
            Some(enum_window_proc),
            (&mut state as *mut SearchState) as LPARAM,
        );
    }

    let (chosen, strategy) = if !state.pid_matched_hwnd.is_null() {
        (state.pid_matched_hwnd, "win32_pid")
    } else if !state.title_fallback_hwnd.is_null() {
        (state.title_fallback_hwnd, "win32_title_match")
    } else {
        (std::ptr::null_mut(), "windows_not_found")
    };

    if !chosen.is_null() {
        unsafe {
            ShowWindow(chosen, SW_RESTORE);
            SetForegroundWindow(chosen);
        }
        return FocusResult {
            focused: true,
            strategy: strategy.to_string(),
            needs_permission: false,
            permission_hint: None,
            message: format!("Focused Windows target via {strategy}"),
        };
    }

    FocusResult {
        focused: false,
        strategy: "windows_not_found".to_string(),
        needs_permission: false,
        permission_hint: None,
        message: format!("Could not find matching top-level window for {}", target.title),
    }
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = &mut *(lparam as *mut SearchState);
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }

    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if let Some(want_pid) = state.target_pid {
        if pid == want_pid {
            state.pid_matched_hwnd = hwnd;
            return 0; // Exact PID match found — stop immediately.
        }
    }

    // Keep first title match as fallback while continuing enumeration if a PID target was provided.
    if state.title_fallback_hwnd.is_null() && !state.hints.is_empty() {
        let len = GetWindowTextLengthW(hwnd);
        if len > 0 {
            let mut buf = vec![0u16; (len + 1) as usize];
            let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if copied > 0 {
                let title = String::from_utf16_lossy(&buf[..copied as usize]).to_ascii_lowercase();
                if state.hints.iter().any(|h| title.contains(h)) {
                    state.title_fallback_hwnd = hwnd;
                    if state.target_pid.is_none() {
                        return 0;
                    }
                }
            }
        }
    }

    1
}
