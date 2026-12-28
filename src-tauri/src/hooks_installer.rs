//! Safe one-click Hook installer & rollback uninstaller for Claude Code, Antigravity, and Codex
//! (DESIGN.md Section 3.1 & 9.1).
//!
//! Guarantees:
//! - Creates a collision-safe sub-second timestamped backup before editing any existing config.
//! - Merges only `deepdeep_managed: true` entries while preserving all existing user settings/hooks.
//! - Escapes `token_path` and `$PWD` safely, passes Bearer auth via `curl -K -` stdin (never in
//!   process argv/`ps`), enforces a fast loopback timeout, and exits `0` silently if DeepDeep is off.
//! - Places Codex `notify` strictly in the TOML root table (before any `[table]` headers),
//!   preserving any pre-existing root `notify` line and restoring it losslessly on uninstall.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use deepdeep_core::types::{HookInstallResult, HookTarget};
use serde_json::{json, Map, Value};
use thiserror::Error;

const DEEPDEEP_MARKER_KEY: &str = "deepdeep_managed";
const CODEX_BLOCK_START: &str = "# >>> deepdeep-hooks-start >>>";
const CODEX_BLOCK_END: &str = "# <<< deepdeep-hooks-end <<<";
const CODEX_SAVED_NOTIFY_PREFIX: &str = "# deepdeep-saved-notify: ";

#[derive(Debug, Error)]
pub enum HookError {
    #[error("could not resolve user home directory")]
    MissingHomeDir,
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse config JSON at {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

/// Resolves the standard native configuration path for a supported [`HookTarget`].
pub fn default_config_path(target: HookTarget) -> Result<PathBuf, HookError> {
    let home = dirs::home_dir().ok_or(HookError::MissingHomeDir)?;
    Ok(match target {
        HookTarget::ClaudeCode => home.join(".claude").join("settings.json"),
        HookTarget::Antigravity => home.join(".gemini").join("antigravity").join("hooks.json"),
        HookTarget::Codex => {
            let codex_home = env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex"));
            codex_home.join("config.toml")
        }
    })
}

/// Installs DeepDeep hooks into the standard ecosystem config file, backing up first.
pub fn install_hooks(
    target: HookTarget,
    port: u16,
    token_path: &Path,
    backup_dir: &Path,
) -> Result<HookInstallResult, HookError> {
    let config_path = default_config_path(target)?;
    install_hooks_at(target, &config_path, backup_dir, port, token_path)
}

/// Uninstalls only DeepDeep-managed hooks from the standard ecosystem config file.
pub fn uninstall_hooks(target: HookTarget) -> Result<HookInstallResult, HookError> {
    let config_path = default_config_path(target)?;
    uninstall_hooks_at(target, &config_path)
}

/// Installs DeepDeep hooks into an explicit `config_path` (used directly by tests and runtime).
pub fn install_hooks_at(
    target: HookTarget,
    config_path: &Path,
    backup_dir: &Path,
    port: u16,
    token_path: &Path,
) -> Result<HookInstallResult, HookError> {
    let backup_path = backup_if_exists(config_path, backup_dir, target)?;

    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).map_err(|source| HookError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    match target {
        HookTarget::ClaudeCode => install_claude_code_hooks(config_path, port, token_path)?,
        HookTarget::Antigravity => install_antigravity_hooks(config_path, port, token_path)?,
        HookTarget::Codex => install_codex_hooks(config_path, port, token_path)?,
    }

    Ok(HookInstallResult {
        target,
        installed: true,
        config_path: config_path.to_string_lossy().into_owned(),
        backup_path: backup_path.map(|p| p.to_string_lossy().into_owned()),
        message: format!("Installed DeepDeep hooks for {:?} (port {port})", target),
    })
}

/// Removes only DeepDeep-managed hooks from an explicit `config_path`, preserving all user hooks.
pub fn uninstall_hooks_at(
    target: HookTarget,
    config_path: &Path,
) -> Result<HookInstallResult, HookError> {
    if !config_path.exists() {
        return Ok(HookInstallResult {
            target,
            installed: false,
            config_path: config_path.to_string_lossy().into_owned(),
            backup_path: None,
            message: "Config file does not exist; nothing to remove".to_string(),
        });
    }

    match target {
        HookTarget::ClaudeCode | HookTarget::Antigravity => uninstall_json_hooks(config_path)?,
        HookTarget::Codex => uninstall_codex_hooks(config_path)?,
    }

    Ok(HookInstallResult {
        target,
        installed: false,
        config_path: config_path.to_string_lossy().into_owned(),
        backup_path: None,
        message: format!("Removed DeepDeep-managed hooks for {:?}", target),
    })
}

fn backup_if_exists(
    config_path: &Path,
    backup_dir: &Path,
    target: HookTarget,
) -> Result<Option<PathBuf>, HookError> {
    if !config_path.exists() {
        return Ok(None);
    }
    fs::create_dir_all(backup_dir).map_err(|source| HookError::Io {
        path: backup_dir.to_path_buf(),
        source,
    })?;
    let stamp = Utc::now().format("%Y%m%dT%H%M%S%.3fZ");
    let ext = config_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("bak");
    let target_tag = match target {
        HookTarget::ClaudeCode => "claude_code",
        HookTarget::Antigravity => "antigravity",
        HookTarget::Codex => "codex",
    };

    let mut backup_path = backup_dir.join(format!("{target_tag}-backup-{stamp}.{ext}"));
    let mut seq = 1u32;
    while backup_path.exists() {
        backup_path = backup_dir.join(format!("{target_tag}-backup-{stamp}-{seq}.{ext}"));
        seq += 1;
    }

    fs::copy(config_path, &backup_path).map_err(|source| HookError::Io {
        path: backup_path.clone(),
        source,
    })?;
    Ok(Some(backup_path))
}

/// Single-quote escapes an arbitrary string for POSIX `sh` (`'` -> `'\''`).
fn posix_single_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

/// Builds the inner POSIX `sh` script body (without outer `sh -c`) that:
/// - Safely reads the local bearer token from `token_path` (single-quoted), exiting `0` if absent.
/// - JSON-escapes `$PWD` and session ID (`\` and `"`).
/// - Feeds `Authorization: Bearer <token>` to `curl -K -` via stdin so the secret never appears
///   in process argv / `ps`.
/// - Enforces a tight loopback timeout and always exits `0` when DeepDeep is not running.
pub fn build_hook_shell_body(
    agent: &str,
    source: &str,
    event_type: &str,
    port: u16,
    token_path: &Path,
) -> String {
    let quoted_token_path = posix_single_quote(&token_path.to_string_lossy());
    format!(
        "TOKEN=$(tr -d '\\r\\n' < {quoted_token_path} 2>/dev/null) || exit 0; \
         [ -n \"$TOKEN\" ] || exit 0; \
         SAFE_CWD=$(printf '%s' \"$PWD\" | sed 's/\\\\/\\\\\\\\/g; s/\"/\\\\\"/g'); \
         SAFE_SID=$(printf '%s' \"${{CLAUDE_SESSION_ID:-${{DEEPDEEP_SESSION_ID:-local}}}}\" | sed 's/\\\\/\\\\\\\\/g; s/\"/\\\\\"/g'); \
         PAYLOAD=$(printf '{{\"schema_version\":1,\"source\":\"{source}\",\"agent\":\"{agent}\",\"session_id\":\"%s\",\"cwd\":\"%s\",\"event_type\":\"{event_type}\",\"payload\":{{\"title\":\"{event_type}\"}}}}' \"$SAFE_SID\" \"$SAFE_CWD\"); \
         printf 'header = \"Authorization: Bearer %s\"\\n' \"$TOKEN\" | curl -fsS --connect-timeout 0.05 --max-time 0.10 -K - -X POST \"http://127.0.0.1:{port}/v1/events\" -H \"Content-Type: application/json\" --data-binary \"$PAYLOAD\" >/dev/null 2>&1 || true"
    )
}

/// Wraps [`build_hook_shell_body`] once in `sh -c '...'` for JSON hook configurations.
fn build_hook_command_string(
    agent: &str,
    source: &str,
    event_type: &str,
    port: u16,
    token_path: &Path,
) -> String {
    let body = build_hook_shell_body(agent, source, event_type, port, token_path);
    format!("sh -c {}", posix_single_quote(&body))
}

fn read_json_object_or_empty(config_path: &Path) -> Result<Map<String, Value>, HookError> {
    if !config_path.exists() {
        return Ok(Map::new());
    }
    let raw = fs::read_to_string(config_path).map_err(|source| HookError::Io {
        path: config_path.to_path_buf(),
        source,
    })?;
    if raw.trim().is_empty() {
        return Ok(Map::new());
    }
    let val: Value = serde_json::from_str(&raw).map_err(|source| HookError::Json {
        path: config_path.to_path_buf(),
        source,
    })?;
    Ok(val.as_object().cloned().unwrap_or_default())
}

fn write_json_object(config_path: &Path, obj: &Map<String, Value>) -> Result<(), HookError> {
    let encoded = serde_json::to_string_pretty(&Value::Object(obj.clone())).map_err(|source| {
        HookError::Json {
            path: config_path.to_path_buf(),
            source,
        }
    })?;
    fs::write(config_path, encoded).map_err(|source| HookError::Io {
        path: config_path.to_path_buf(),
        source,
    })
}

fn install_claude_code_hooks(
    config_path: &Path,
    port: u16,
    token_path: &Path,
) -> Result<(), HookError> {
    let mut root = read_json_object_or_empty(config_path)?;
    let hooks_obj = root
        .entry("hooks".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !hooks_obj.is_object() {
        *hooks_obj = Value::Object(Map::new());
    }
    let hooks_map = hooks_obj.as_object_mut().expect("hooks is object");

    let mappings = [
        ("SessionStart", "session_start"),
        ("UserPromptSubmit", "prompt_submit"),
        ("PreToolUse", "tool_start"),
        ("PostToolUse", "tool_end"),
        ("PostToolUseFailure", "tool_fail"),
        ("PermissionRequest", "permission_request"),
        ("Notification", "notification"),
        ("Stop", "turn_stop"),
        ("SubagentStop", "subagent_stop"),
    ];

    for (claude_event, canonical_event) in mappings {
        let entry_val = hooks_map
            .entry(claude_event.to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if !entry_val.is_array() {
            *entry_val = Value::Array(Vec::new());
        }
        let arr = entry_val.as_array_mut().expect("event hooks is array");
        prune_deepdeep_entries(arr);

        let cmd = build_hook_command_string(
            "claude_code",
            "claude_code_hook",
            canonical_event,
            port,
            token_path,
        );
        arr.push(json!({
            DEEPDEEP_MARKER_KEY: true,
            "matcher": "",
            "hooks": [{
                "type": "command",
                "command": cmd,
                DEEPDEEP_MARKER_KEY: true
            }]
        }));
    }

    write_json_object(config_path, &root)
}

fn install_antigravity_hooks(
    config_path: &Path,
    port: u16,
    token_path: &Path,
) -> Result<(), HookError> {
    let mut root = read_json_object_or_empty(config_path)?;
    let hooks_obj = root
        .entry("hooks".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !hooks_obj.is_object() {
        *hooks_obj = Value::Object(Map::new());
    }
    let hooks_map = hooks_obj.as_object_mut().expect("hooks is object");

    let mappings = [
        ("PromptSubmit", "prompt_submit"),
        ("PreToolUse", "tool_start"),
        ("PostToolUse", "tool_end"),
        ("PermissionRequest", "permission_request"),
        ("TurnStop", "turn_stop"),
    ];

    for (ag_event, canonical_event) in mappings {
        let entry_val = hooks_map
            .entry(ag_event.to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if !entry_val.is_array() {
            *entry_val = Value::Array(Vec::new());
        }
        let arr = entry_val.as_array_mut().expect("event hooks is array");
        prune_deepdeep_entries(arr);

        let cmd = build_hook_command_string(
            "antigravity",
            "antigravity_hook",
            canonical_event,
            port,
            token_path,
        );
        arr.push(json!({
            DEEPDEEP_MARKER_KEY: true,
            "type": "command",
            "command": cmd
        }));
    }

    write_json_object(config_path, &root)
}

fn uninstall_json_hooks(config_path: &Path) -> Result<(), HookError> {
    let mut root = read_json_object_or_empty(config_path)?;
    if let Some(hooks_map) = root.get_mut("hooks").and_then(Value::as_object_mut) {
        let mut empty_keys = Vec::new();
        for (key, val) in hooks_map.iter_mut() {
            if let Some(arr) = val.as_array_mut() {
                prune_deepdeep_entries(arr);
                if arr.is_empty() {
                    empty_keys.push(key.clone());
                }
            }
        }
        for key in empty_keys {
            hooks_map.remove(&key);
        }
    }
    write_json_object(config_path, &root)
}

/// Removes ONLY entries explicitly marked `"deepdeep_managed": true`.
/// For nested Claude Code matcher objects that are NOT themselves marked `deepdeep_managed`,
/// strips only any marked inner hooks while preserving all user hooks untouched.
fn prune_deepdeep_entries(arr: &mut Vec<Value>) {
    arr.retain_mut(|item| {
        if has_deepdeep_marker(item) {
            return false;
        }
        if let Some(inner) = item.get_mut("hooks").and_then(Value::as_array_mut) {
            let had_items = !inner.is_empty();
            inner.retain(|h| !has_deepdeep_marker(h));
            if had_items && inner.is_empty() {
                return false;
            }
        }
        true
    });
}

fn has_deepdeep_marker(val: &Value) -> bool {
    val.get(DEEPDEEP_MARKER_KEY)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn install_codex_hooks(config_path: &Path, port: u16, token_path: &Path) -> Result<(), HookError> {
    let existing = if config_path.exists() {
        fs::read_to_string(config_path).map_err(|source| HookError::Io {
            path: config_path.to_path_buf(),
            source,
        })?
    } else {
        String::new()
    };

    // Strip any previously installed DeepDeep block (restoring saved user notify line if present).
    let restored = strip_codex_managed_block(&existing);

    // Split TOML into root-table lines (before first `[table]` header) and table-section tail.
    let mut root_lines: Vec<String> = Vec::new();
    let mut table_lines: Vec<String> = Vec::new();
    let mut saved_notify: Option<String> = None;
    let mut in_table_section = false;

    for line in restored.lines() {
        let trimmed = line.trim();
        if !in_table_section && trimmed.starts_with('[') {
            in_table_section = true;
        }

        if in_table_section {
            table_lines.push(line.to_string());
        } else if is_root_notify_assignment(trimmed) {
            saved_notify = Some(line.to_string());
        } else {
            root_lines.push(line.to_string());
        }
    }

    // Build TOML root block WITHOUT double-wrapping `sh -c`.
    let body = build_hook_shell_body("codex", "codex_hook", "notification", port, token_path);
    let toml_body = escape_toml_basic_string(&body);

    let mut block = String::new();
    block.push_str(CODEX_BLOCK_START);
    block.push('\n');
    if let Some(orig) = saved_notify {
        block.push_str(CODEX_SAVED_NOTIFY_PREFIX);
        block.push_str(&orig);
        block.push('\n');
    }
    block.push_str(&format!("notify = [\"sh\", \"-c\", \"{toml_body}\"]\n"));
    block.push_str(CODEX_BLOCK_END);

    // Assemble root_lines + managed block + table_lines cleanly.
    while root_lines.last().is_some_and(|l| l.trim().is_empty()) {
        root_lines.pop();
    }
    let mut out = String::new();
    if !root_lines.is_empty() {
        out.push_str(&root_lines.join("\n"));
        out.push_str("\n\n");
    }
    out.push_str(&block);
    out.push('\n');
    if !table_lines.is_empty() {
        out.push('\n');
        out.push_str(&table_lines.join("\n"));
        out.push('\n');
    }

    fs::write(config_path, out).map_err(|source| HookError::Io {
        path: config_path.to_path_buf(),
        source,
    })
}

fn uninstall_codex_hooks(config_path: &Path) -> Result<(), HookError> {
    let existing = fs::read_to_string(config_path).map_err(|source| HookError::Io {
        path: config_path.to_path_buf(),
        source,
    })?;
    let restored = strip_codex_managed_block(&existing);
    fs::write(config_path, restored).map_err(|source| HookError::Io {
        path: config_path.to_path_buf(),
        source,
    })
}

fn strip_codex_managed_block(content: &str) -> String {
    let mut out_lines: Vec<String> = Vec::new();
    let mut inside_block = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed == CODEX_BLOCK_START {
            inside_block = true;
            continue;
        }
        if trimmed == CODEX_BLOCK_END {
            inside_block = false;
            continue;
        }
        if inside_block {
            if let Some(saved) = line.strip_prefix(CODEX_SAVED_NOTIFY_PREFIX) {
                out_lines.push(saved.to_string());
            }
            continue;
        }
        out_lines.push(line.to_string());
    }

    // Trim excessive leading/trailing blank lines cleanly while preserving internal formatting.
    let mut cleaned: Vec<String> = Vec::new();
    let mut prev_blank = false;
    for line in out_lines {
        let is_blank = line.trim().is_empty();
        if is_blank && (cleaned.is_empty() || prev_blank) {
            continue;
        }
        cleaned.push(line);
        prev_blank = is_blank;
    }
    while cleaned.last().is_some_and(|l| l.trim().is_empty()) {
        cleaned.pop();
    }

    if cleaned.is_empty() {
        String::new()
    } else {
        format!("{}\n", cleaned.join("\n"))
    }
}

fn is_root_notify_assignment(trimmed_line: &str) -> bool {
    if trimmed_line.starts_with('#') {
        return false;
    }
    let Some((key, _)) = trimmed_line.split_once('=') else {
        return false;
    };
    key.trim() == "notify"
}

fn escape_toml_basic_string(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use tempfile::tempdir;

    #[test]
    fn claude_code_hooks_merge_preserves_user_hooks_and_custom_local_webhooks() {
        let dir = tempdir().unwrap();
        let settings_path = dir.path().join("settings.json");
        let backup_dir = dir.path().join("backups");
        let token_path = dir.path().join("user's $token dir/local_token");

        let original = json!({
            "theme": "dark",
            "hooks": {
                "PreToolUse": [
                    {
                        "matcher": "Bash",
                        "hooks": [{ "type": "command", "command": "echo user-hook" }]
                    },
                    {
                        "matcher": "",
                        "hooks": [{ "type": "command", "command": "curl http://127.0.0.1:9999/v1/events" }]
                    }
                ]
            }
        });
        fs::write(
            &settings_path,
            serde_json::to_string_pretty(&original).unwrap(),
        )
        .unwrap();

        let res1 = install_hooks_at(
            HookTarget::ClaudeCode,
            &settings_path,
            &backup_dir,
            47821,
            &token_path,
        )
        .unwrap();
        assert!(res1.installed);
        let b1 = PathBuf::from(res1.backup_path.as_ref().unwrap());
        assert!(b1.is_file());

        // Immediate back-to-back reinstall creates a distinct non-clobbering backup file
        let res2 = install_hooks_at(
            HookTarget::ClaudeCode,
            &settings_path,
            &backup_dir,
            47822,
            &token_path,
        )
        .unwrap();
        let b2 = PathBuf::from(res2.backup_path.as_ref().unwrap());
        assert!(b2.is_file());
        assert_ne!(b1, b2);

        let after_install: Value =
            serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(after_install["theme"], "dark");
        let pre_tool = after_install["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre_tool.len(), 3); // 2 user hooks + 1 DeepDeep hook (idempotent)

        // Hook script passes Authorization header via stdin (`curl -K -`), never on CLI argv
        let dd_cmd = pre_tool[2]["hooks"][0]["command"].as_str().unwrap();
        assert!(dd_cmd.contains("-K -"));
        assert!(!dd_cmd.contains("-H \"Authorization: Bearer"));

        // Uninstall removes ONLY DeepDeep hook — preserves user's own 127.0.0.1/v1/events webhook!
        let un = uninstall_hooks_at(HookTarget::ClaudeCode, &settings_path).unwrap();
        assert!(!un.installed);
        let after_uninstall: Value =
            serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
        let pre_tool_after = after_uninstall["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre_tool_after.len(), 2);
        assert_eq!(pre_tool_after[0]["hooks"][0]["command"], "echo user-hook");
        assert_eq!(
            pre_tool_after[1]["hooks"][0]["command"],
            "curl http://127.0.0.1:9999/v1/events"
        );
        assert!(after_uninstall["hooks"].get("SessionStart").is_none());
    }

    #[test]
    fn codex_toml_places_notify_in_root_table_preserves_existing_and_has_valid_shell_quoting() {
        let dir = tempdir().unwrap();
        let backup_dir = dir.path().join("backups");
        let token_dir = dir.path().join("dir with 'quote' and $dollar");
        fs::create_dir_all(&token_dir).unwrap();
        let token_path = token_dir.join("local_token");
        fs::write(&token_path, "secret_tok_1234567890abcdef1234567890\n").unwrap();

        let codex_cfg = dir.path().join("config.toml");
        let initial_toml = concat!(
            "model = \"gpt-5-codex\"\n",
            "notify = [\"echo\", \"user-notify\"]\n\n",
            "[mcp_servers.docs]\n",
            "command = \"npx\"\n",
            "args = [\"-y\", \"docs-mcp\"]\n",
        );
        fs::write(&codex_cfg, initial_toml).unwrap();

        let res = install_hooks_at(
            HookTarget::Codex,
            &codex_cfg,
            &backup_dir,
            47821,
            &token_path,
        )
        .unwrap();
        assert!(res.installed);

        let installed = fs::read_to_string(&codex_cfg).unwrap();
        // `notify = ...` must appear BEFORE `[mcp_servers.docs]` (TOML root table, not inside a section!)
        let notify_pos = installed.find("notify = [\"sh\", \"-c\"").expect("notify line");
        let table_pos = installed.find("[mcp_servers.docs]").expect("table header");
        assert!(
            notify_pos < table_pos,
            "Codex notify must be in root table before [mcp_servers.docs]:\n{installed}"
        );
        // No duplicate active root notify lines
        let active_notify_count = installed
            .lines()
            .filter(|l| is_root_notify_assignment(l.trim()))
            .count();
        assert_eq!(active_notify_count, 1);
        // No double `sh -c` wrapping
        assert!(!installed.contains("sh -c 'sh -c"));

        // Execute the generated shell hook body on Unix against a closed port with tricky PWD/token_path:
        // must parse cleanly under `sh` and exit 0 silently!
        #[cfg(unix)]
        {
            let body =
                build_hook_shell_body("codex", "codex_hook", "notification", 1, &token_path);
            let status = Command::new("sh")
                .arg("-c")
                .arg(&body)
                .current_dir(&token_dir)
                .status()
                .unwrap();
            assert!(
                status.success(),
                "hook shell body must exit 0 silently even with quotes/$ in path and closed port"
            );
        }

        // Uninstall restores the original user root `notify` and `[mcp_servers.docs]` cleanly
        uninstall_hooks_at(HookTarget::Codex, &codex_cfg).unwrap();
        let restored = fs::read_to_string(&codex_cfg).unwrap();
        assert!(restored.contains("model = \"gpt-5-codex\""));
        assert!(restored.contains("notify = [\"echo\", \"user-notify\"]"));
        assert!(restored.contains("[mcp_servers.docs]"));
        assert!(!restored.contains(CODEX_BLOCK_START));
    }
}
