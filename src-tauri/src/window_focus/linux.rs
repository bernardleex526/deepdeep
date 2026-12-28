//! Linux window activator supporting X11 (`wmctrl` / `xdotool`) and graceful Wayland fallback
//! (DESIGN.md Section 7.3 & 10).

use std::env;
use std::process::Command;

use deepdeep_core::types::FocusResult;

use crate::window_focus::FocusTarget;

pub fn focus(target: &FocusTarget) -> FocusResult {
    let session_type = env::var("XDG_SESSION_TYPE")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let hints = target.title_hints();

    if session_type == "wayland" {
        // Wayland restricts arbitrary window raising; fall back to opening working directory if available.
        if let Some(cwd) = &target.cwd {
            if std::path::Path::new(cwd).exists() {
                if let Ok(status) = Command::new("xdg-open").arg(cwd).status() {
                    if status.success() {
                        return FocusResult {
                            focused: true,
                            strategy: "linux_wayland_xdg_open".to_string(),
                            needs_permission: false,
                            permission_hint: Some(
                                "Wayland restricts programmatic window focusing; opened project directory instead.".to_string(),
                            ),
                            message: format!("Opened session directory {cwd} on Wayland"),
                        };
                    }
                }
            }
        }
        return FocusResult {
            focused: false,
            strategy: "linux_wayland_fallback".to_string(),
            needs_permission: false,
            permission_hint: Some(
                "Wayland compositors restrict background window raising; switch to the target terminal manually.".to_string(),
            ),
            message: format!("Wayland session detected for {}", target.title),
        };
    }

    // X11 strategy 1: xdotool by PID
    if let Some(pid) = target.source_pid {
        if let Ok(out) = Command::new("xdotool")
            .args(["search", "--pid", &pid.to_string()])
            .output()
        {
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if let Some(win_id) = stdout.lines().next().map(str::trim).filter(|s| !s.is_empty())
                {
                    if Command::new("xdotool")
                        .args(["windowactivate", win_id])
                        .status()
                        .is_ok_and(|s| s.success())
                    {
                        return FocusResult {
                            focused: true,
                            strategy: "linux_x11_xdotool_pid".to_string(),
                            needs_permission: false,
                            permission_hint: None,
                            message: format!("Activated X11 window {win_id} for PID {pid}"),
                        };
                    }
                }
            }
        }
    }

    // X11 strategy 2: wmctrl by title hint
    for hint in &hints {
        if Command::new("wmctrl")
            .args(["-a", hint])
            .status()
            .is_ok_and(|s| s.success())
        {
            return FocusResult {
                focused: true,
                strategy: "linux_x11_wmctrl_title".to_string(),
                needs_permission: false,
                permission_hint: None,
                message: format!("Activated X11 window matching `{hint}`"),
            };
        }
    }

    // X11 strategy 3: xdotool by window title
    for hint in &hints {
        if let Ok(out) = Command::new("xdotool")
            .args(["search", "--name", hint])
            .output()
        {
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if let Some(win_id) = stdout.lines().next().map(str::trim).filter(|s| !s.is_empty())
                {
                    if Command::new("xdotool")
                        .args(["windowactivate", win_id])
                        .status()
                        .is_ok_and(|s| s.success())
                    {
                        return FocusResult {
                            focused: true,
                            strategy: "linux_x11_xdotool_title".to_string(),
                            needs_permission: false,
                            permission_hint: None,
                            message: format!("Activated X11 window {win_id} matching `{hint}`"),
                        };
                    }
                }
            }
        }
    }

    FocusResult {
        focused: false,
        strategy: "linux_fallback".to_string(),
        needs_permission: false,
        permission_hint: None,
        message: format!(
            "Could not focus window for {} (install `wmctrl` or `xdotool` on X11)",
            target.title
        ),
    }
}
