//! Defensive adapters normalizing external agent transcripts and HTTP/Hook payloads
//! into canonical [`AgentEvent`] values.

pub mod antigravity;
pub mod claude_code;
pub mod codex;
pub mod generic_http;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use chrono::DateTime;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::event::{AgentEvent, AgentKind, HostApp};

/// Maximum single JSONL line size (1 MiB) parsed in full before defensive header-only truncation
/// (DESIGN.md Section 10).
pub const MAX_TRANSCRIPT_LINE_BYTES: usize = 1024 * 1024;

/// Prefix slice size inspected when extracting headers from oversized (> 1 MiB) JSONL lines.
pub(crate) const OVERSIZED_HEADER_PREFIX_BYTES: usize = 4096;

/// Internal sentinel emitted by the bounded file reader when a line exceeds
/// [`MAX_TRANSCRIPT_LINE_BYTES`], allowing adapters to parse header metadata in O(1) memory.
pub(crate) const OVERSIZED_LINE_MARKER: &str = "\x1eDEEPDEEP_OVERSIZED_LINE:";

pub(crate) fn parse_oversized_marker(line: &str) -> Option<(usize, &str)> {
    let rest = line.strip_prefix(OVERSIZED_LINE_MARKER)?;
    let (len_str, prefix) = rest.split_once('\x1e')?;
    let original_len = len_str.parse::<usize>().ok()?;
    Some((original_len, prefix))
}

#[derive(Debug, Error)]
pub enum AdapterError {
    #[error("malformed payload: {0}")]
    MalformedPayload(String),
    #[error("missing required field: {0}")]
    MissingField(&'static str),
    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Contextual metadata supplied to a [`TranscriptAdapter`] when parsing raw log lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ParseContext {
    pub source_path: Option<PathBuf>,
    pub default_session_id: Option<String>,
    pub host_app_hint: Option<HostApp>,
    pub redact_secrets: bool,
}

impl Default for ParseContext {
    fn default() -> Self {
        Self {
            source_path: None,
            default_session_id: None,
            host_app_hint: None,
            redact_secrets: true,
        }
    }
}

/// Defensive parser trait implemented by each supported agent transcript ecosystem
/// (Claude Code, Codex, Antigravity, etc.).
pub trait TranscriptAdapter: Send + Sync {
    /// Canonical [`AgentKind`] emitted by this adapter.
    fn agent_kind(&self) -> AgentKind;

    /// Stable adapter identifier (e.g. `"claude_code"`, `"codex"`, `"antigravity"`).
    fn name(&self) -> &'static str;

    /// Returns `true` if `path` appears to be a transcript belonging to this adapter.
    fn matches_path(&self, path: &Path) -> bool;

    /// Defensively parses a single JSONL line into zero, one, or multiple [`AgentEvent`]s.
    ///
    /// Implementations must tolerate unknown fields, missing optional properties, malformed
    /// JSON, and oversized lines (`> MAX_TRANSCRIPT_LINE_BYTES`) without panicking or aborting
    /// file tailing.
    fn parse_line(&self, line: &str, ctx: &ParseContext) -> Vec<AgentEvent>;

    /// Parses a multi-line JSONL chunk, allowing adapters to propagate session/tool context
    /// across lines when available.
    fn parse_lines(&self, content: &str, ctx: &ParseContext) -> Vec<AgentEvent> {
        content
            .lines()
            .filter(|line| !line.trim().is_empty())
            .flat_map(|line| self.parse_line(line, ctx))
            .collect()
    }
}

/// Returns the default set of built-in transcript adapters.
pub fn default_adapters() -> Vec<Box<dyn TranscriptAdapter>> {
    vec![
        Box::new(claude_code::ClaudeCodeAdapter::new()),
        Box::new(codex::CodexAdapter::new()),
        Box::new(antigravity::AntigravityAdapter::new()),
    ]
}

/// Selects the first matching [`TranscriptAdapter`] for `path`, if any.
pub fn detect_adapter_for_path(path: &Path) -> Option<Box<dyn TranscriptAdapter>> {
    default_adapters()
        .into_iter()
        .find(|adapter| adapter.matches_path(path))
}

/// Stateful per-file transcript parser preserving cross-line metadata (`session_id`, `cwd`,
/// `model`, `branch`, and in-flight tool calls) across incremental tail polls.
#[derive(Debug)]
pub enum FileParserState {
    ClaudeCode(claude_code::ClaudeCodeParser),
    Codex(codex::CodexParser),
    Antigravity(antigravity::AntigravityParser),
}

impl FileParserState {
    /// Creates a fresh stateful parser matching `path`, if supported.
    pub fn for_path(path: &Path) -> Option<Self> {
        if claude_code::ClaudeCodeAdapter::new().matches_path(path) {
            Some(Self::ClaudeCode(claude_code::ClaudeCodeParser::new()))
        } else if codex::CodexAdapter::new().matches_path(path) {
            Some(Self::Codex(codex::CodexParser::new()))
        } else if antigravity::AntigravityAdapter::new().matches_path(path) {
            Some(Self::Antigravity(antigravity::AntigravityParser::new()))
        } else {
            None
        }
    }

    /// Parses one JSONL line while updating retained per-file state.
    pub fn parse_line(&mut self, line: &str, ctx: &ParseContext) -> Vec<AgentEvent> {
        match self {
            Self::ClaudeCode(p) => p.parse_line(line, ctx),
            Self::Codex(p) => p.parse_line(line, ctx),
            Self::Antigravity(p) => p.parse_line(line, ctx),
        }
    }

    /// Parses a slice of newly tailed lines in order while preserving state across polls.
    pub fn parse_lines_iter<'a, I>(&mut self, lines: I, ctx: &ParseContext) -> Vec<AgentEvent>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut out = Vec::new();
        for line in lines {
            if !line.trim().is_empty() {
                out.extend(self.parse_line(line, ctx));
            }
        }
        out
    }
}

/// Parses an RFC 3339 timestamp string or epoch millisecond number from a JSON value.
pub(crate) fn parse_timestamp_ms(val: Option<&Value>) -> Option<i64> {
    let val = val?;
    if let Some(ms) = val.as_i64() {
        return Some(ms);
    }
    if let Some(s) = val.as_str() {
        if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
            return Some(dt.timestamp_millis());
        }
        if let Ok(ms) = s.parse::<i64>() {
            return Some(ms);
        }
    }
    None
}

/// Trims, collapses whitespace/newlines, and truncates text safely to `max_chars`.
pub(crate) fn truncate_summary(raw: &str, max_chars: usize) -> String {
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= max_chars {
        return normalized;
    }
    let mut out: String = normalized.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Returns a valid UTF-8 prefix slice of at most `max_bytes`.
pub(crate) fn utf8_prefix(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

/// Extracts a simple JSON string field `"key":"value"` from a truncated line prefix without
/// parsing the full JSON document.
pub(crate) fn extract_prefix_str(prefix: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = prefix.find(&needle)? + needle.len();
    let rest = prefix[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;

    let mut out = String::new();
    let mut escaped = false;
    for ch in rest.chars() {
        if escaped {
            match ch {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

/// Extracts a boolean field `"key":true|false` from a truncated line prefix.
pub(crate) fn extract_prefix_bool(prefix: &str, key: &str) -> Option<bool> {
    let needle = format!("\"{key}\"");
    let start = prefix.find(&needle)? + needle.len();
    let rest = prefix[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

/// Extracts a basename for concise tool summaries.
pub(crate) fn short_path_label(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| truncate_summary(path, 60))
}

/// Parses `Exit code: <n>` from Codex shell tool output text.
pub(crate) fn extract_exit_code_from_text(text: &str) -> Option<i32> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?im)^Exit\s+code:\s*(-?\d+)").expect("valid regex"));
    re.captures(text)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<i32>().ok())
}

/// Parses `Wall time: <float> seconds` from Codex shell tool output text into milliseconds.
pub(crate) fn extract_wall_time_ms_from_text(text: &str) -> Option<u64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?im)^Wall\s+time:\s*([0-9]+(?:\.[0-9]+)?)\s*s(?:ec(?:ond)?s?)?")
            .expect("valid regex")
    });
    re.captures(text)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<f64>().ok())
        .map(|secs| (secs.max(0.0) * 1000.0).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_adapter_routes_known_transcript_paths() {
        assert_eq!(
            detect_adapter_for_path(Path::new("/home/u/.claude/projects/foo/abc.jsonl"))
                .map(|a| a.name()),
            Some("claude_code")
        );
        assert_eq!(
            detect_adapter_for_path(Path::new(
                "/home/u/.codex/sessions/2026/12/26/rollout-2026-12-26T09-10-00-abc.jsonl"
            ))
            .map(|a| a.name()),
            Some("codex")
        );
        assert_eq!(
            detect_adapter_for_path(Path::new(
                "/home/u/.gemini/antigravity/brain/conv-1/.system_generated/logs/transcript.jsonl"
            ))
            .map(|a| a.name()),
            Some("antigravity")
        );
    }
}
