//! macOS window activator checking running bundles first (so we never cold-launch an idle
//! terminal), matching across all title hints via System Events AXRaise, and falling back
//! gracefully with Accessibility guidance when assistive permissions are missing.

use std::process::Command;

use deepdeep_core::event::HostApp;
use deepdeep_core::types::FocusResult;

use crate::window_focus::FocusTarget;

pub fn focus(target: &FocusTarget) -> FocusResult {
    let candidates = candidate_bundle_ids(target.host_app);
    let hints: Vec<String> = target
        .title_hints()
        .into_iter()
        .map(|h| escape_applescript(&h))
        .filter(|h| !h.is_empty())
        .collect();

    for bundle_id in candidates {
        // Never cold-launch a non-running terminal/app when scanning fallback bundle IDs.
        if !is_bundle_running(bundle_id) {
            continue;
        }

        if !hints.is_empty() {
            let hints_list = hints
                .iter()
                .map(|h| format!("\"{h}\""))
                .collect::<Vec<_>>()
                .join(", ");

            let script = format!(
                r#"tell application id "{bundle_id}" to activate
tell application "System Events"
    set procList to every process whose bundle identifier is "{bundle_id}"
    if (count of procList) > 0 then
        set targetProc to item 1 of procList
        set titleHints to {{{hints_list}}}
        repeat with hintStr in titleHints
            repeat with w in windows of targetProc
                if (name of w) contains (hintStr as text) then
                    perform action "AXRaise" of w
                    return "matched"
                end if
            end repeat
        end repeat
    end if
end tell
return "activated""#
            );

            if let Ok(output) = Command::new("osascript").arg("-e").arg(&script).output() {
                if output.status.success() {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    let matched = stdout.trim() == "matched";
                    return FocusResult {
                        focused: true,
                        strategy: if matched {
                            "macos_accessibility_title".to_string()
                        } else {
                            "macos_bundle_activate".to_string()
                        },
                        needs_permission: false,
                        permission_hint: None,
                        message: format!("Activated macOS app ({bundle_id})"),
                    };
                }
                let stderr = String::from_utf8_lossy(&output.stderr);
                if stderr.contains("-1719")
                    || stderr.contains("assistive")
                    || stderr.contains("1002")
                {
                    let _ = Command::new("open").arg("-b").arg(bundle_id).status();
                    return FocusResult {
                        focused: true,
                        strategy: "macos_bundle_fallback".to_string(),
                        needs_permission: true,
                        permission_hint: Some(
                            "请在「系统设置 → 隐私与安全性 → 辅助功能」中授予 DeepDeep 权限以精确切换指定标签/窗口".to_string(),
                        ),
                        message: format!(
                            "Activated {bundle_id}; Accessibility permission required for exact window matching"
                        ),
                    };
                }
            }
        }

        if let Ok(status) = Command::new("open").arg("-b").arg(bundle_id).status() {
            if status.success() {
                return FocusResult {
                    focused: true,
                    strategy: "macos_bundle_activate".to_string(),
                    needs_permission: false,
                    permission_hint: None,
                    message: format!("Activated macOS app ({bundle_id})"),
                };
            }
        }
    }

    FocusResult {
        focused: false,
        strategy: "macos_not_found".to_string(),
        needs_permission: false,
        permission_hint: None,
        message: format!("Could not locate running macOS window for {}", target.title),
    }
}

fn is_bundle_running(bundle_id: &str) -> bool {
    let script = format!("application id \"{bundle_id}\" is running");
    Command::new("osascript")
        .arg("-e")
        .arg(&script)
        .output()
        .is_ok_and(|out| {
            out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "true"
        })
}

fn candidate_bundle_ids(host_app: HostApp) -> &'static [&'static str] {
    match host_app {
        HostApp::Orca => &["com.orca.app", "dev.orca.app"],
        HostApp::CodexDesktop => &["com.openai.codex"],
        HostApp::AntigravityApp => &["com.google.antigravity", "dev.antigravity.app"],
        HostApp::AntigravityIde => &["com.google.antigravity.ide", "com.microsoft.VSCode"],
        HostApp::Terminal | HostApp::Unknown => &[
            "com.googlecode.iterm2",
            "dev.warp.Warp-Stable",
            "com.mitchellh.ghostty",
            "com.apple.Terminal",
            "com.microsoft.VSCode",
        ],
    }
}

fn escape_applescript(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ")
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}
