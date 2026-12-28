//! Git worktree normalization and parent-process host application correlation
//! (DESIGN.md Section 3.1).
//!
//! Collapses sibling git worktrees (e.g., Orca parallel tasks) onto one shared canonical
//! `repo_id` while retaining each worktree's individual `branch` label.

use std::fs;
use std::path::{Path, PathBuf};

use sysinfo::{Pid, ProcessesToUpdate, System};

use crate::collector::{ProcessCorrelation, WorktreeInfo};
use crate::event::{AgentEvent, HostApp};

/// Resolves normalized git repository (`repo_id`), display `repo_name`, and `branch`
/// for `cwd`, supporting both normal checkouts and git worktrees (`.git` file pointing
/// to `<common_dir>/worktrees/<name>`).
pub fn resolve_git_worktree(cwd: &Path) -> Option<WorktreeInfo> {
    if !cwd.exists() {
        return None;
    }

    let start_dir = if cwd.is_file() {
        cwd.parent()?
    } else {
        cwd
    };

    let repo_root = find_git_root(start_dir)?;
    let dot_git = repo_root.join(".git");

    let (git_dir, common_dir, is_worktree) = if dot_git.is_dir() {
        let canonical = dot_git.canonicalize().unwrap_or(dot_git);
        (canonical.clone(), canonical, false)
    } else if dot_git.is_file() {
        let raw = fs::read_to_string(&dot_git).ok()?;
        let gitdir_str = raw
            .lines()
            .find_map(|line| line.trim().strip_prefix("gitdir:"))?
            .trim();
        let git_dir_path = resolve_relative(&repo_root, Path::new(gitdir_str));
        let git_dir = git_dir_path.canonicalize().unwrap_or(git_dir_path);

        let common_dir = resolve_common_dir(&git_dir);
        (git_dir, common_dir, true)
    } else {
        return None;
    };

    let branch = read_git_branch(&git_dir);
    let remote_origin = read_origin_remote_url(&common_dir);

    let canonical_root_dir = common_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| repo_root.clone());

    let repo_id = remote_origin
        .as_deref()
        .and_then(normalize_remote_url_to_repo_id)
        .unwrap_or_else(|| canonical_root_dir.to_string_lossy().into_owned());

    let repo_name = repo_id
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            canonical_root_dir
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "unknown".to_string());

    Some(WorktreeInfo {
        cwd: start_dir.to_path_buf(),
        repo_id,
        repo_name,
        branch,
        is_worktree,
    })
}

/// Walks the process ancestry of `pid` using `sysinfo` to detect host apps such as Orca,
/// Codex Desktop, Antigravity App/IDE, or local terminals.
pub fn detect_host_app_for_pid(pid: u32) -> HostApp {
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::All, true);

    let mut names = Vec::new();
    let mut cursor = Some(Pid::from_u32(pid));
    for _ in 0..10 {
        let Some(current_pid) = cursor else {
            break;
        };
        let Some(proc_info) = system.process(current_pid) else {
            break;
        };
        names.push(proc_info.name().to_string_lossy().into_owned());
        cursor = proc_info.parent();
    }

    detect_host_app_from_names(names.iter().map(String::as_str))
}

/// Pure host-app classifier operating on a sequence of ancestor process names (child -> parent).
pub fn detect_host_app_from_names<'a>(ancestry: impl IntoIterator<Item = &'a str>) -> HostApp {
    let mut fallback_terminal = false;
    for raw in ancestry {
        let lower = raw.trim().to_ascii_lowercase();
        let stem = lower.strip_suffix(".exe").unwrap_or(&lower);

        if stem == "orca" || stem.starts_with("orca-") || stem.contains("orca.app") {
            return HostApp::Orca;
        }
        if stem.contains("antigravity-ide") || stem.contains("antigravity ide") {
            return HostApp::AntigravityIde;
        }
        if stem.contains("antigravity") {
            return HostApp::AntigravityApp;
        }
        if stem.contains("codex-desktop")
            || stem.contains("codex desktop")
            || stem.contains("com.openai.codex")
        {
            return HostApp::CodexDesktop;
        }
        if matches!(
            stem,
            "iterm2"
                | "iterm"
                | "terminal"
                | "warp"
                | "ghostty"
                | "wezterm-gui"
                | "wezterm"
                | "kitty"
                | "alacritty"
                | "windowsterminal"
                | "wt"
                | "gnome-terminal"
                | "konsole"
                | "tmux"
        ) {
            fallback_terminal = true;
        }
    }

    if fallback_terminal {
        HostApp::Terminal
    } else {
        HostApp::Unknown
    }
}

/// Computes full process + git worktree correlation for an optional PID and `cwd`.
pub fn correlate(pid: Option<u32>, cwd: Option<&Path>) -> ProcessCorrelation {
    let host_app = pid.map(detect_host_app_for_pid).unwrap_or(HostApp::Unknown);
    let worktree = cwd.and_then(resolve_git_worktree);
    ProcessCorrelation {
        source_pid: pid,
        host_app,
        worktree,
    }
}

/// Enriches an [`AgentEvent`] in place with normalized `repo_id`, `branch`, and `host_app`
/// whenever those fields are missing.
pub fn correlate_event(event: &mut AgentEvent) {
    if (event.repo_id.is_none() || event.branch.is_none()) && event.cwd.is_some() {
        if let Some(wt) = event
            .cwd
            .as_deref()
            .and_then(|c| resolve_git_worktree(Path::new(c)))
        {
            if event.repo_id.is_none() {
                event.repo_id = Some(wt.repo_id);
            }
            if event.branch.is_none() {
                event.branch = wt.branch;
            }
        }
    }

    if event.host_app == HostApp::Unknown {
        if let Some(pid) = event.source_pid {
            let detected = detect_host_app_for_pid(pid);
            if detected != HostApp::Unknown {
                event.host_app = detected;
            }
        }
    }
}

fn find_git_root(start: &Path) -> Option<PathBuf> {
    let mut current = Some(start);
    while let Some(dir) = current {
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
        current = dir.parent();
    }
    None
}

fn resolve_relative(base: &Path, target: &Path) -> PathBuf {
    if target.is_absolute() {
        target.to_path_buf()
    } else {
        base.join(target)
    }
}

fn resolve_common_dir(git_dir: &Path) -> PathBuf {
    let commondir_file = git_dir.join("commondir");
    if let Ok(raw) = fs::read_to_string(&commondir_file) {
        let rel = raw.trim();
        if !rel.is_empty() {
            let candidate = resolve_relative(git_dir, Path::new(rel));
            return candidate.canonicalize().unwrap_or(candidate);
        }
    }
    // Fallback: `<common>/.git/worktrees/<name>` -> `<common>/.git`
    if let Some(parent) = git_dir.parent() {
        if parent.file_name().and_then(|s| s.to_str()) == Some("worktrees") {
            if let Some(grandparent) = parent.parent() {
                return grandparent
                    .canonicalize()
                    .unwrap_or_else(|_| grandparent.to_path_buf());
            }
        }
    }
    git_dir.to_path_buf()
}

fn read_git_branch(git_dir: &Path) -> Option<String> {
    let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let trimmed = head.trim();
    if let Some(ref_path) = trimmed.strip_prefix("ref:") {
        let ref_path = ref_path.trim();
        let branch = ref_path
            .strip_prefix("refs/heads/")
            .unwrap_or(ref_path)
            .to_string();
        return (!branch.is_empty()).then_some(branch);
    }
    // Detached HEAD: return short commit SHA
    if trimmed.len() >= 7 {
        Some(trimmed[..7].to_string())
    } else {
        None
    }
}

fn read_origin_remote_url(common_dir: &Path) -> Option<String> {
    let config_raw = fs::read_to_string(common_dir.join("config")).ok()?;
    let mut in_origin_section = false;
    for line in config_raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let inner = trimmed[1..trimmed.len() - 1].trim();
            in_origin_section = inner == r#"remote "origin""#;
            continue;
        }
        if in_origin_section {
            if let Some((key, val)) = trimmed.split_once('=') {
                if key.trim().eq_ignore_ascii_case("url") {
                    let url = val.trim();
                    if !url.is_empty() {
                        return Some(url.to_string());
                    }
                }
            }
        }
    }
    None
}

/// Normalizes SSH or HTTPS Git remote URLs (e.g. `git@github.com:owner/repo.git` or
/// `https://github.com/owner/repo.git`) into a stable `owner/repo` repository identifier.
pub fn normalize_remote_url_to_repo_id(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches('/').trim_end_matches(".git");
    if trimmed.is_empty() {
        return None;
    }

    // SSH SCP-like form: git@github.com:owner/repo
    if !trimmed.contains("://") {
        if let Some((_, path)) = trimmed.split_once(':') {
            let clean = path.trim_start_matches('/');
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }

    // URL form: https://github.com/owner/repo or ssh://git@github.com/owner/repo
    if let Some((_, after_scheme)) = trimmed.split_once("://") {
        if let Some((_, path)) = after_scheme.split_once('/') {
            let clean = path.trim_start_matches('/');
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn normalizes_main_repo_and_sibling_worktrees_to_same_repo_id() {
        let dir = tempdir().unwrap();
        let main_repo = dir.path().join("deepdeep");
        let dot_git = main_repo.join(".git");
        let wt_meta_a = dot_git.join("worktrees/feat-hud");
        let wt_meta_b = dot_git.join("worktrees/fix-eta");

        fs::create_dir_all(&wt_meta_a).unwrap();
        fs::create_dir_all(&wt_meta_b).unwrap();
        fs::write(dot_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(
            dot_git.join("config"),
            "[core]\n\trepositoryformatversion = 0\n[remote \"origin\"]\n\turl = git@github.com:bernardleex526/deepdeep.git\n",
        )
        .unwrap();

        fs::write(wt_meta_a.join("HEAD"), "ref: refs/heads/feat/hud\n").unwrap();
        fs::write(wt_meta_a.join("commondir"), "../..\n").unwrap();

        fs::write(wt_meta_b.join("HEAD"), "ref: refs/heads/fix/eta\n").unwrap();
        fs::write(wt_meta_b.join("commondir"), "../..\n").unwrap();

        let wt_dir_a = dir.path().join("worktrees/deepdeep-feat-hud");
        let wt_dir_b = dir.path().join("worktrees/deepdeep-fix-eta");
        fs::create_dir_all(wt_dir_a.join("src")).unwrap();
        fs::create_dir_all(&wt_dir_b).unwrap();
        fs::write(
            wt_dir_a.join(".git"),
            format!("gitdir: {}\n", wt_meta_a.display()),
        )
        .unwrap();
        fs::write(
            wt_dir_b.join(".git"),
            format!("gitdir: {}\n", wt_meta_b.display()),
        )
        .unwrap();

        let main_info = resolve_git_worktree(&main_repo).unwrap();
        let wt_a_info = resolve_git_worktree(&wt_dir_a.join("src")).unwrap();
        let wt_b_info = resolve_git_worktree(&wt_dir_b).unwrap();

        assert_eq!(main_info.repo_id, "bernardleex526/deepdeep");
        assert_eq!(wt_a_info.repo_id, "bernardleex526/deepdeep");
        assert_eq!(wt_b_info.repo_id, "bernardleex526/deepdeep");

        assert!(!main_info.is_worktree);
        assert!(wt_a_info.is_worktree);
        assert!(wt_b_info.is_worktree);

        assert_eq!(main_info.branch.as_deref(), Some("main"));
        assert_eq!(wt_a_info.branch.as_deref(), Some("feat/hud"));
        assert_eq!(wt_b_info.branch.as_deref(), Some("fix/eta"));
    }

    #[test]
    fn detects_host_app_from_process_ancestry_names() {
        assert_eq!(
            detect_host_app_from_names(["claude", "zsh", "Orca"]),
            HostApp::Orca
        );
        assert_eq!(
            detect_host_app_from_names(["codex", "zsh", "Orca"]),
            HostApp::Orca
        );
        assert_eq!(
            detect_host_app_from_names(["codex", "zsh", "iTerm2"]),
            HostApp::Terminal
        );
        assert_eq!(
            detect_host_app_from_names(["node", "Codex Desktop"]),
            HostApp::CodexDesktop
        );
        assert_eq!(
            detect_host_app_from_names(["agent", "antigravity-ide"]),
            HostApp::AntigravityIde
        );
        assert_eq!(
            detect_host_app_from_names(["claude", "zsh", "iTerm2"]),
            HostApp::Terminal
        );
        assert_eq!(
            detect_host_app_from_names(["unknown-daemon"]),
            HostApp::Unknown
        );
    }

    #[test]
    fn normalizes_ssh_and_https_git_remote_urls() {
        assert_eq!(
            normalize_remote_url_to_repo_id("https://github.com/bernardleex526/deepdeep.git")
                .as_deref(),
            Some("bernardleex526/deepdeep")
        );
        assert_eq!(
            normalize_remote_url_to_repo_id("git@github.com:bernardleex526/deepdeep.git")
                .as_deref(),
            Some("bernardleex526/deepdeep")
        );
    }
}
