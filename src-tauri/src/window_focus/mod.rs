//! Cross-platform window activator bringing the target terminal, ADE, or desktop agent
//! window to the foreground (DESIGN.md Section 7.3).

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use deepdeep_core::event::HostApp;
use deepdeep_core::types::{FocusResult, SessionProgressView};

/// Metadata used to identify and focus the target desktop window for an agent session.
#[derive(Debug, Clone)]
pub struct FocusTarget {
    pub host_app: HostApp,
    pub source_pid: Option<u32>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub repo_name: Option<String>,
    pub title: String,
}

impl FocusTarget {
    pub fn from_session(view: &SessionProgressView, source_pid: Option<u32>) -> Self {
        Self {
            host_app: view.host_app,
            source_pid,
            cwd: view.cwd.clone(),
            branch: view.branch.clone(),
            repo_name: view.repo_name.clone(),
            title: view.title.clone(),
        }
    }

    /// Returns candidate window-title substrings ordered from most specific to least specific.
    pub fn title_hints(&self) -> Vec<String> {
        let mut hints = Vec::new();
        if let Some(branch) = &self.branch {
            if !branch.trim().is_empty() {
                hints.push(branch.clone());
            }
        }
        if let Some(repo) = &self.repo_name {
            if !repo.trim().is_empty() {
                hints.push(repo.clone());
            }
        }
        if let Some(cwd) = &self.cwd {
            if let Some(leaf) = std::path::Path::new(cwd)
                .file_name()
                .and_then(|s| s.to_str())
            {
                if !leaf.is_empty() && !hints.iter().any(|h| h == leaf) {
                    hints.push(leaf.to_string());
                }
            }
        }
        hints
    }
}

/// Attempts to focus the desktop window corresponding to `target` using the best platform strategy.
pub fn focus_window(target: &FocusTarget) -> FocusResult {
    #[cfg(target_os = "macos")]
    {
        macos::focus(target)
    }
    #[cfg(target_os = "windows")]
    {
        windows::focus(target)
    }
    #[cfg(target_os = "linux")]
    {
        linux::focus(target)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = target;
        FocusResult {
            focused: false,
            strategy: "unsupported_platform".to_string(),
            needs_permission: false,
            permission_hint: None,
            message: "Window activation is not supported on this platform".to_string(),
        }
    }
}
