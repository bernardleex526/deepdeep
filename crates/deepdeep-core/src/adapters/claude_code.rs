//! Defensive Claude Code JSONL transcript adapter.
//!
//! Handles `user` prompts, `assistant` `tool_use` blocks (including `TodoWrite` /
//! `TaskCreate` / `TaskUpdate` explicit plans and `Bash` command normalization),
//! `user` `tool_result` blocks (`ToolEnd` / `ToolFail`), `end_turn` summaries,
//! `system`/`turn_duration` completion metadata, and >1 MiB line header extraction.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{json, Value};

use crate::adapters::{
    extract_prefix_bool, extract_prefix_str, parse_oversized_marker, parse_timestamp_ms,
    short_path_label, truncate_summary, utf8_prefix, ParseContext, TranscriptAdapter,
    MAX_TRANSCRIPT_LINE_BYTES, OVERSIZED_HEADER_PREFIX_BYTES,
};
use crate::event::{
    now_utc_ms, AgentEvent, AgentKind, EventType, HostApp, IngestChannel, PlanItem, PlanItemStatus,
    CURRENT_SCHEMA_VERSION,
};
use crate::predictor::EtaPredictor;

#[derive(Debug, Clone)]
struct PendingTool {
    raw_tool: String,
    command_sig: Option<String>,
    started_at_ms: i64,
}

/// Stateful per-file Claude Code transcript parser preserving pending `tool_use` context
/// across incremental file polls.
#[derive(Debug, Default)]
pub struct ClaudeCodeParser {
    pending_tools: HashMap<String, PendingTool>,
}

impl ClaudeCodeParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn parse_line(&mut self, line: &str, ctx: &ParseContext) -> Vec<AgentEvent> {
        ClaudeCodeAdapter::new().parse_line_with_state(line, ctx, &mut self.pending_tools)
    }
}

/// Defensive transcript parser for Claude Code (`~/.claude/projects/<slug>/*.jsonl`).
#[derive(Debug, Default)]
pub struct ClaudeCodeAdapter;

impl ClaudeCodeAdapter {
    pub fn new() -> Self {
        Self
    }

    fn parse_line_with_state(
        &self,
        line: &str,
        ctx: &ParseContext,
        pending_tools: &mut HashMap<String, PendingTool>,
    ) -> Vec<AgentEvent> {
        if let Some((original_len, prefix)) = parse_oversized_marker(line) {
            return self.parse_oversized_line_header(prefix, original_len, ctx, pending_tools);
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }

        // Single-line byte cap protection (> 1 MiB): never deserialize giant payload in full.
        if trimmed.len() > MAX_TRANSCRIPT_LINE_BYTES {
            return self.parse_oversized_line_header(trimmed, trimmed.len(), ctx, pending_tools);
        }

        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            return Vec::new();
        };
        let Some(obj) = value.as_object() else {
            return Vec::new();
        };

        let Some(line_type) = obj.get("type").and_then(Value::as_str) else {
            return Vec::new();
        };

        let uuid = obj
            .get("uuid")
            .and_then(Value::as_str)
            .map(str::to_string);
        let session_id = obj
            .get("sessionId")
            .or_else(|| obj.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| ctx.default_session_id.clone())
            .unwrap_or_else(|| "claude-unknown".to_string());
        let parent_session_id = obj
            .get("parentSessionId")
            .or_else(|| obj.get("parent_session_id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let cwd = obj.get("cwd").and_then(Value::as_str).map(str::to_string);
        let branch = obj
            .get("gitBranch")
            .or_else(|| obj.get("branch"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let timestamp_ms = parse_timestamp_ms(obj.get("timestamp")).unwrap_or_else(now_utc_ms);
        let host_app = ctx.host_app_hint.unwrap_or(HostApp::Terminal);

        let mut events = Vec::new();

        match line_type {
            "user" => {
                let Some(message) = obj.get("message").and_then(Value::as_object) else {
                    return Vec::new();
                };
                match message.get("content") {
                    Some(Value::String(prompt)) => {
                        let event_id = uuid
                            .clone()
                            .unwrap_or_else(|| format!("cc:{session_id}:{timestamp_ms}:prompt"));
                        events.push(AgentEvent {
                            event_id,
                            schema_version: CURRENT_SCHEMA_VERSION,
                            agent: AgentKind::ClaudeCode,
                            host_app,
                            model: None,
                            session_id: session_id.clone(),
                            parent_session_id: parent_session_id.clone(),
                            turn_id: None,
                            cwd: cwd.clone(),
                            repo_id: None,
                            branch: branch.clone(),
                            source_pid: None,
                            event_type: EventType::PromptSubmit,
                            timestamp_ms,
                            duration_ms: None,
                            summary: truncate_summary(prompt, 160),
                            raw_tool: None,
                            command_sig: None,
                            plan_items: None,
                            payload_json: json!({ "prompt": prompt }),
                            ingest_channel: IngestChannel::Transcript,
                        });
                    }
                    Some(Value::Array(blocks)) => {
                        for (idx, block) in blocks.iter().enumerate() {
                            let Some(bobj) = block.as_object() else {
                                continue;
                            };
                            if bobj.get("type").and_then(Value::as_str) != Some("tool_result") {
                                continue;
                            }
                            let tool_use_id = bobj
                                .get("tool_use_id")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let is_error = bobj
                                .get("is_error")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            let content_text = extract_tool_result_text(bobj.get("content"));

                            let pending = if !tool_use_id.is_empty() {
                                pending_tools.remove(tool_use_id)
                            } else {
                                None
                            };

                            let (raw_tool, command_sig, duration_ms) = match pending {
                                Some(p) => (
                                    Some(p.raw_tool),
                                    p.command_sig,
                                    Some(timestamp_ms.saturating_sub(p.started_at_ms).max(0) as u64),
                                ),
                                None => (None, None, None),
                            };

                            let event_type = if is_error {
                                EventType::ToolFail
                            } else {
                                EventType::ToolEnd
                            };
                            let base_id = uuid
                                .as_deref()
                                .unwrap_or(tool_use_id);
                            let event_id = if base_id.is_empty() {
                                format!("cc:{session_id}:{timestamp_ms}:tr:{idx}")
                            } else {
                                format!("cc:{base_id}:tr:{idx}")
                            };

                            let summary = if content_text.is_empty() {
                                raw_tool
                                    .as_deref()
                                    .map(|t| format!("{t} finished"))
                                    .unwrap_or_else(|| "Tool finished".to_string())
                            } else {
                                truncate_summary(&content_text, 160)
                            };

                            events.push(AgentEvent {
                                event_id,
                                schema_version: CURRENT_SCHEMA_VERSION,
                                agent: AgentKind::ClaudeCode,
                                host_app,
                                model: None,
                                session_id: session_id.clone(),
                                parent_session_id: parent_session_id.clone(),
                                turn_id: None,
                                cwd: cwd.clone(),
                                repo_id: None,
                                branch: branch.clone(),
                                source_pid: None,
                                event_type,
                                timestamp_ms,
                                duration_ms,
                                summary,
                                raw_tool,
                                command_sig,
                                plan_items: None,
                                payload_json: json!({
                                    "tool_use_id": tool_use_id,
                                    "is_error": is_error,
                                    "output": truncate_summary(&content_text, 512),
                                }),
                                ingest_channel: IngestChannel::Transcript,
                            });
                        }
                    }
                    _ => {}
                }
            }
            "assistant" => {
                let Some(message) = obj.get("message").and_then(Value::as_object) else {
                    return Vec::new();
                };
                let model = message
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let stop_reason = message.get("stop_reason").and_then(Value::as_str);

                let Some(blocks) = message.get("content").and_then(Value::as_array) else {
                    return Vec::new();
                };

                let mut emitted_tool = false;
                let mut text_parts: Vec<&str> = Vec::new();

                for (idx, block) in blocks.iter().enumerate() {
                    let Some(bobj) = block.as_object() else {
                        continue;
                    };
                    match bobj.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(t) = bobj.get("text").and_then(Value::as_str) {
                                if !t.trim().is_empty() {
                                    text_parts.push(t);
                                }
                            }
                        }
                        Some("tool_use") => {
                            emitted_tool = true;
                            let tool_id = bobj.get("id").and_then(Value::as_str).unwrap_or("");
                            let tool_name = bobj
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown_tool");
                            let input = bobj.get("input").cloned().unwrap_or(Value::Null);

                            let event_id = if !tool_id.is_empty() {
                                format!("cc:{tool_id}:start")
                            } else if let Some(u) = &uuid {
                                format!("cc:{u}:tu:{idx}")
                            } else {
                                format!("cc:{session_id}:{timestamp_ms}:tu:{idx}")
                            };

                            if is_plan_tool(tool_name) {
                                let plan_items = parse_claude_plan_items(tool_name, tool_id, &input);
                                let completed = plan_items
                                    .iter()
                                    .filter(|i| i.status == PlanItemStatus::Completed)
                                    .count();
                                let summary = format!(
                                    "Plan update ({completed}/{})",
                                    plan_items.len()
                                );
                                events.push(AgentEvent {
                                    event_id,
                                    schema_version: CURRENT_SCHEMA_VERSION,
                                    agent: AgentKind::ClaudeCode,
                                    host_app,
                                    model: model.clone(),
                                    session_id: session_id.clone(),
                                    parent_session_id: parent_session_id.clone(),
                                    turn_id: None,
                                    cwd: cwd.clone(),
                                    repo_id: None,
                                    branch: branch.clone(),
                                    source_pid: None,
                                    event_type: EventType::PlanUpdate,
                                    timestamp_ms,
                                    duration_ms: None,
                                    summary,
                                    raw_tool: Some(tool_name.to_string()),
                                    command_sig: None,
                                    plan_items: Some(plan_items),
                                    payload_json: json!({
                                        "tool_use_id": tool_id,
                                        "tool_name": tool_name,
                                        "input": input,
                                    }),
                                    ingest_channel: IngestChannel::Transcript,
                                });
                            } else {
                                let raw_command = input
                                    .get("command")
                                    .and_then(Value::as_str);
                                let command_sig =
                                    raw_command.and_then(EtaPredictor::normalize_command);

                                if !tool_id.is_empty() {
                                    pending_tools.insert(
                                        tool_id.to_string(),
                                        PendingTool {
                                            raw_tool: tool_name.to_string(),
                                            command_sig: command_sig.clone(),
                                            started_at_ms: timestamp_ms,
                                        },
                                    );
                                }

                                let summary = build_tool_start_summary(tool_name, &input);
                                events.push(AgentEvent {
                                    event_id,
                                    schema_version: CURRENT_SCHEMA_VERSION,
                                    agent: AgentKind::ClaudeCode,
                                    host_app,
                                    model: model.clone(),
                                    session_id: session_id.clone(),
                                    parent_session_id: parent_session_id.clone(),
                                    turn_id: None,
                                    cwd: cwd.clone(),
                                    repo_id: None,
                                    branch: branch.clone(),
                                    source_pid: None,
                                    event_type: EventType::ToolStart,
                                    timestamp_ms,
                                    duration_ms: None,
                                    summary,
                                    raw_tool: Some(tool_name.to_string()),
                                    command_sig,
                                    plan_items: None,
                                    payload_json: json!({
                                        "tool_use_id": tool_id,
                                        "tool_name": tool_name,
                                        "input": input,
                                    }),
                                    ingest_channel: IngestChannel::Transcript,
                                });
                            }
                        }
                        _ => {}
                    }
                }

                // Emit AssistantText for final end_turn responses or text-only assistant messages.
                if (!emitted_tool || stop_reason == Some("end_turn")) && !text_parts.is_empty() {
                    let combined = text_parts.join("\n");
                    let event_id = uuid
                        .clone()
                        .unwrap_or_else(|| format!("cc:{session_id}:{timestamp_ms}:text"));
                    events.push(AgentEvent {
                        event_id,
                        schema_version: CURRENT_SCHEMA_VERSION,
                        agent: AgentKind::ClaudeCode,
                        host_app,
                        model,
                        session_id,
                        parent_session_id,
                        turn_id: None,
                        cwd,
                        repo_id: None,
                        branch,
                        source_pid: None,
                        event_type: EventType::AssistantText,
                        timestamp_ms,
                        duration_ms: None,
                        summary: truncate_summary(&combined, 160),
                        raw_tool: None,
                        command_sig: None,
                        plan_items: None,
                        payload_json: json!({
                            "text": combined,
                            "stop_reason": stop_reason,
                        }),
                        ingest_channel: IngestChannel::Transcript,
                    });
                }
            }
            "system" => {
                let subtype = obj.get("subtype").and_then(Value::as_str);
                if subtype == Some("turn_duration") {
                    let duration_ms = obj
                        .get("durationMs")
                        .or_else(|| obj.get("duration_ms"))
                        .and_then(Value::as_u64);
                    let event_id = uuid
                        .clone()
                        .unwrap_or_else(|| format!("cc:{session_id}:{timestamp_ms}:turn_stop"));
                    events.push(AgentEvent {
                        event_id,
                        schema_version: CURRENT_SCHEMA_VERSION,
                        agent: AgentKind::ClaudeCode,
                        host_app,
                        model: None,
                        session_id,
                        parent_session_id,
                        turn_id: None,
                        cwd,
                        repo_id: None,
                        branch,
                        source_pid: None,
                        event_type: EventType::TurnStop,
                        timestamp_ms,
                        duration_ms,
                        summary: "Turn completed".to_string(),
                        raw_tool: None,
                        command_sig: None,
                        plan_items: None,
                        payload_json: json!({
                            "subtype": "turn_duration",
                            "duration_ms": duration_ms,
                        }),
                        ingest_channel: IngestChannel::Transcript,
                    });
                }
            }
            _ => {}
        }

        if ctx.redact_secrets {
            for ev in &mut events {
                ev.redact_in_place();
            }
        }
        events
    }

    fn parse_oversized_line_header(
        &self,
        line: &str,
        original_len: usize,
        ctx: &ParseContext,
        pending_tools: &mut HashMap<String, PendingTool>,
    ) -> Vec<AgentEvent> {
        let prefix = utf8_prefix(line, OVERSIZED_HEADER_PREFIX_BYTES);
        let line_type = extract_prefix_str(prefix, "type");
        if line_type.as_deref() != Some("user") || !prefix.contains("\"tool_result\"") {
            return Vec::new();
        }

        let uuid = extract_prefix_str(prefix, "uuid");
        let session_id = extract_prefix_str(prefix, "sessionId")
            .or_else(|| ctx.default_session_id.clone())
            .unwrap_or_else(|| "claude-unknown".to_string());
        let cwd = extract_prefix_str(prefix, "cwd");
        let branch = extract_prefix_str(prefix, "gitBranch");
        let timestamp_ms = extract_prefix_str(prefix, "timestamp")
            .and_then(|ts| parse_timestamp_ms(Some(&Value::String(ts))))
            .unwrap_or_else(now_utc_ms);
        let tool_use_id = extract_prefix_str(prefix, "tool_use_id").unwrap_or_default();
        let is_error = extract_prefix_bool(prefix, "is_error").unwrap_or(false);

        let pending = if !tool_use_id.is_empty() {
            pending_tools.remove(&tool_use_id)
        } else {
            None
        };
        let (raw_tool, command_sig, duration_ms) = match pending {
            Some(p) => (
                Some(p.raw_tool),
                p.command_sig,
                Some(timestamp_ms.saturating_sub(p.started_at_ms).max(0) as u64),
            ),
            None => (None, None, None),
        };

        let event_id = uuid
            .map(|u| format!("cc:{u}:oversized"))
            .unwrap_or_else(|| format!("cc:{session_id}:{timestamp_ms}:oversized"));

        let mut ev = AgentEvent {
            event_id,
            schema_version: CURRENT_SCHEMA_VERSION,
            agent: AgentKind::ClaudeCode,
            host_app: ctx.host_app_hint.unwrap_or(HostApp::Terminal),
            model: None,
            session_id,
            parent_session_id: None,
            turn_id: None,
            cwd,
            repo_id: None,
            branch,
            source_pid: None,
            event_type: if is_error {
                EventType::ToolFail
            } else {
                EventType::ToolEnd
            },
            timestamp_ms,
            duration_ms,
            summary: format!("Tool result truncated ({original_len} bytes)"),
            raw_tool,
            command_sig,
            plan_items: None,
            payload_json: json!({
                "truncated_oversized_line": true,
                "original_bytes": original_len,
                "tool_use_id": tool_use_id,
                "is_error": is_error,
            }),
            ingest_channel: IngestChannel::Transcript,
        };
        if ctx.redact_secrets {
            ev.redact_in_place();
        }
        vec![ev]
    }
}

impl TranscriptAdapter for ClaudeCodeAdapter {
    fn agent_kind(&self) -> AgentKind {
        AgentKind::ClaudeCode
    }

    fn name(&self) -> &'static str {
        "claude_code"
    }

    fn matches_path(&self, path: &Path) -> bool {
        let is_jsonl = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"));
        if !is_jsonl {
            return false;
        }
        let path_str = path.to_string_lossy();
        path_str.contains(".claude") || path_str.contains("claude_code")
    }

    fn parse_line(&self, line: &str, ctx: &ParseContext) -> Vec<AgentEvent> {
        let mut pending = HashMap::new();
        self.parse_line_with_state(line, ctx, &mut pending)
    }

    fn parse_lines(&self, content: &str, ctx: &ParseContext) -> Vec<AgentEvent> {
        let mut pending = HashMap::new();
        let mut out = Vec::new();
        for line in content.lines() {
            if !line.trim().is_empty() {
                out.extend(self.parse_line_with_state(line, ctx, &mut pending));
            }
        }
        out
    }
}

fn is_plan_tool(name: &str) -> bool {
    matches!(name, "TodoWrite" | "TaskCreate" | "TaskUpdate")
}

fn parse_claude_plan_items(tool_name: &str, tool_id: &str, input: &Value) -> Vec<PlanItem> {
    if let Some(todos) = input.get("todos").and_then(Value::as_array) {
        return todos
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let obj = item.as_object()?;
                let id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{}", i + 1));
                let label = obj
                    .get("content")
                    .or_else(|| obj.get("title"))
                    .or_else(|| obj.get("label"))
                    .or_else(|| obj.get("subject"))
                    .and_then(Value::as_str)?
                    .to_string();
                let status = obj
                    .get("status")
                    .and_then(Value::as_str)
                    .map(PlanItemStatus::from_str_loose)
                    .unwrap_or(PlanItemStatus::Pending);
                Some(PlanItem {
                    id,
                    label,
                    status,
                    started_at_ms: None,
                    ended_at_ms: None,
                    elapsed_ms: None,
                    estimated_ms: None,
                    is_added_dynamically: false,
                })
            })
            .collect();
    }

    // Fallback for single-task TaskCreate / TaskUpdate calls.
    if matches!(tool_name, "TaskCreate" | "TaskUpdate") {
        let id = input
            .get("taskId")
            .or_else(|| input.get("id"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| (!tool_id.is_empty()).then_some(tool_id))
            .unwrap_or("task_1")
            .to_string();
        let label = input
            .get("subject")
            .or_else(|| input.get("title"))
            .or_else(|| input.get("description"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default();
        let status = input
            .get("status")
            .and_then(Value::as_str)
            .map(PlanItemStatus::from_str_loose)
            .unwrap_or(PlanItemStatus::Pending);
        return vec![PlanItem {
            id,
            label,
            status,
            started_at_ms: None,
            ended_at_ms: None,
            elapsed_ms: None,
            estimated_ms: None,
            is_added_dynamically: tool_name == "TaskCreate",
        }];
    }

    Vec::new()
}

fn build_tool_start_summary(tool_name: &str, input: &Value) -> String {
    if let Some(desc) = input.get("description").and_then(Value::as_str) {
        return truncate_summary(desc, 120);
    }
    if let Some(cmd) = input.get("command").and_then(Value::as_str) {
        return truncate_summary(&format!("{tool_name}: {cmd}"), 120);
    }
    if let Some(fp) = input
        .get("file_path")
        .or_else(|| input.get("path"))
        .and_then(Value::as_str)
    {
        return format!("{tool_name} {}", short_path_label(fp));
    }
    if let Some(pat) = input.get("pattern").and_then(Value::as_str) {
        return truncate_summary(&format!("{tool_name} {pat}"), 120);
    }
    tool_name.to_string()
}

fn extract_tool_result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn fixture_path(rel: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(rel)
    }

    #[test]
    fn parses_claude_explicit_plan_fixture_with_redaction_and_retries() {
        let content =
            fs::read_to_string(fixture_path("claude_code/explicit_plan_session.jsonl")).unwrap();
        let adapter = ClaudeCodeAdapter::new();
        let events = adapter.parse_lines(&content, &ParseContext::default());

        assert!(
            (34..=38).contains(&events.len()),
            "expected 34..=38 events, got {}",
            events.len()
        );

        let prompts: Vec<_> = events
            .iter()
            .filter(|e| e.event_type == EventType::PromptSubmit)
            .collect();
        assert_eq!(prompts.len(), 2);
        // Fake secret on line 28 must be scrubbed in both summary and payload_json
        assert!(!prompts[1].summary.contains("sk-test-"));
        assert!(prompts[1].summary.contains("[REDACTED]"));
        assert!(!prompts[1].payload_json.to_string().contains("sk-test-"));

        let plan_updates: Vec<_> = events
            .iter()
            .filter(|e| e.event_type == EventType::PlanUpdate)
            .collect();
        assert_eq!(plan_updates.len(), 5);
        assert_eq!(plan_updates[0].plan_items.as_ref().unwrap().len(), 4);

        let tool_starts: Vec<_> = events
            .iter()
            .filter(|e| e.event_type == EventType::ToolStart)
            .collect();
        assert_eq!(tool_starts.len(), 10);

        let bash_starts: Vec<_> = tool_starts
            .iter()
            .filter(|e| e.raw_tool.as_deref() == Some("Bash"))
            .collect();
        assert_eq!(bash_starts.len(), 4);
        for ev in bash_starts {
            assert_eq!(ev.command_sig.as_deref(), Some("cargo test"));
        }

        let tool_fails: Vec<_> = events
            .iter()
            .filter(|e| e.event_type == EventType::ToolFail)
            .collect();
        assert_eq!(tool_fails.len(), 2);
        assert_eq!(tool_fails[0].command_sig.as_deref(), Some("cargo test"));

        let turn_stops: Vec<_> = events
            .iter()
            .filter(|e| e.event_type == EventType::TurnStop)
            .collect();
        assert_eq!(turn_stops.len(), 2);
        assert_eq!(turn_stops[0].duration_ms, Some(154_500));
        assert_eq!(turn_stops[1].duration_ms, Some(26_300));
    }

    #[test]
    fn parses_claude_malformed_and_huge_lines_resiliently() {
        let content =
            fs::read_to_string(fixture_path("claude_code/malformed_and_huge_lines.jsonl")).unwrap();
        let adapter = ClaudeCodeAdapter::new();
        let events = adapter.parse_lines(&content, &ParseContext::default());

        // Expect: PromptSubmit (L1), ToolStart (L6), header-extracted ToolEnd (L7 >1.5MB),
        // AssistantText (L10), TurnStop (L11) = 5 events without panicking!
        assert_eq!(events.len(), 5);
        assert_eq!(events[0].event_type, EventType::PromptSubmit);
        assert_eq!(events[1].event_type, EventType::ToolStart);
        assert_eq!(events[1].command_sig.as_deref(), Some("cargo build"));
        assert_eq!(events[2].event_type, EventType::ToolEnd);
        assert_eq!(
            events[2]
                .payload_json
                .get("truncated_oversized_line")
                .and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(events[3].event_type, EventType::AssistantText);
        assert_eq!(events[4].event_type, EventType::TurnStop);
        assert_eq!(events[4].duration_ms, Some(32_200));
    }

    #[test]
    fn task_create_and_task_update_avoid_id_and_label_collisions() {
        let adapter = ClaudeCodeAdapter::new();
        let line1 = r#"{"type":"assistant","uuid":"a1","sessionId":"s1","timestamp":"2026-12-26T09:00:00.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_tc_1","name":"TaskCreate","input":{"subject":"Implement auth"}},{"type":"tool_use","id":"toolu_tc_2","name":"TaskCreate","input":{"subject":"Add tests"}}],"stop_reason":"tool_use"}}"#;
        let line2 = r#"{"type":"assistant","uuid":"a2","sessionId":"s1","timestamp":"2026-12-26T09:00:10.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_tu_1","name":"TaskUpdate","input":{"taskId":"toolu_tc_1","status":"completed"}}],"stop_reason":"tool_use"}}"#;

        let evs1 = adapter.parse_line(line1, &ParseContext::default());
        assert_eq!(evs1.len(), 2);
        let item1 = &evs1[0].plan_items.as_ref().unwrap()[0];
        let item2 = &evs1[1].plan_items.as_ref().unwrap()[0];
        assert_eq!(item1.id, "toolu_tc_1");
        assert_eq!(item2.id, "toolu_tc_2");
        assert_ne!(item1.id, item2.id);

        let evs2 = adapter.parse_line(line2, &ParseContext::default());
        assert_eq!(evs2.len(), 1);
        let upd = &evs2[0].plan_items.as_ref().unwrap()[0];
        assert_eq!(upd.id, "toolu_tc_1");
        assert_eq!(upd.status, PlanItemStatus::Completed);
        assert!(upd.label.is_empty(), "TaskUpdate must not overwrite label with tool name");
    }
}
