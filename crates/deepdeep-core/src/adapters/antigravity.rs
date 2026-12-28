//! Defensive Antigravity (CLI / App / IDE) JSONL transcript adapter.
//!
//! Handles `USER_INPUT`, `PLANNER_RESPONSE` (`update_steps`, `view_file`,
//! `replace_file_content`, `run_command`, final `response_text` + `stop_reason: "STOP"`),
//! and `TOOL_RESULT`.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{json, Value};

use crate::adapters::{
    parse_timestamp_ms, short_path_label, truncate_summary, ParseContext, TranscriptAdapter,
    MAX_TRANSCRIPT_LINE_BYTES,
};
use crate::event::{
    now_utc_ms, AgentEvent, AgentKind, EventType, HostApp, IngestChannel, PlanItem, PlanItemStatus,
    CURRENT_SCHEMA_VERSION,
};
use crate::predictor::EtaPredictor;

#[derive(Debug, Default)]
struct AntigravityState {
    model: Option<String>,
    cwd: Option<String>,
    pending_calls: HashMap<String, (String, Option<String>)>,
}

/// Stateful per-file Antigravity transcript parser preserving `model`, `cwd`, and pending
/// tool calls across incremental file polls.
#[derive(Debug, Default)]
pub struct AntigravityParser {
    state: AntigravityState,
}

impl AntigravityParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn parse_line(&mut self, line: &str, ctx: &ParseContext) -> Vec<AgentEvent> {
        AntigravityAdapter::new().parse_line_with_state(line, ctx, &mut self.state)
    }
}

/// Defensive parser for Antigravity JSONL transcripts.
#[derive(Debug, Default)]
pub struct AntigravityAdapter;

impl AntigravityAdapter {
    pub fn new() -> Self {
        Self
    }

    fn parse_line_with_state(
        &self,
        line: &str,
        ctx: &ParseContext,
        state: &mut AntigravityState,
    ) -> Vec<AgentEvent> {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_TRANSCRIPT_LINE_BYTES {
            return Vec::new();
        }

        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            return Vec::new();
        };
        let Some(obj) = value.as_object() else {
            return Vec::new();
        };

        let Some(entry_type) = obj.get("type").and_then(Value::as_str) else {
            return Vec::new();
        };
        let step_index = obj.get("step_index").and_then(Value::as_u64).unwrap_or(0);
        let session_id = obj
            .get("conversation_id")
            .or_else(|| obj.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| ctx.default_session_id.clone())
            .unwrap_or_else(|| "antigravity-unknown".to_string());
        let timestamp_ms = parse_timestamp_ms(obj.get("timestamp")).unwrap_or_else(now_utc_ms);
        let host_app = infer_antigravity_host_app(ctx);

        if let Some(model) = obj.get("model").and_then(Value::as_str) {
            state.model = Some(model.to_string());
        }
        if let Some(cwd) = obj.get("cwd").and_then(Value::as_str) {
            state.cwd = Some(cwd.to_string());
        }

        let mut events = Vec::new();

        match entry_type {
            "USER_INPUT" => {
                let text = obj
                    .get("user_input")
                    .and_then(|u| u.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                events.push(AgentEvent {
                    event_id: format!("ag:{session_id}:s{step_index}:prompt"),
                    schema_version: CURRENT_SCHEMA_VERSION,
                    agent: AgentKind::Antigravity,
                    host_app,
                    model: state.model.clone(),
                    session_id,
                    parent_session_id: None,
                    turn_id: None,
                    cwd: state.cwd.clone(),
                    repo_id: None,
                    branch: None,
                    source_pid: None,
                    event_type: EventType::PromptSubmit,
                    timestamp_ms,
                    duration_ms: None,
                    summary: truncate_summary(text, 160),
                    raw_tool: None,
                    command_sig: None,
                    plan_items: None,
                    payload_json: json!({ "prompt": text }),
                    ingest_channel: IngestChannel::Transcript,
                });
            }
            "PLANNER_RESPONSE" => {
                let tool_calls = obj
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();

                for (idx, call) in tool_calls.iter().enumerate() {
                    let Some(cobj) = call.as_object() else {
                        continue;
                    };
                    let call_id = cobj.get("id").and_then(Value::as_str).unwrap_or("");
                    let tool_name = cobj.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let args = cobj.get("args").cloned().unwrap_or(Value::Null);

                    if let Some(cwd) = args
                        .get("Cwd")
                        .or_else(|| args.get("cwd"))
                        .and_then(Value::as_str)
                    {
                        state.cwd = Some(cwd.to_string());
                    }

                    let event_id = if !call_id.is_empty() {
                        format!("ag:{session_id}:{call_id}:start")
                    } else {
                        format!("ag:{session_id}:s{step_index}:tc{idx}")
                    };

                    if tool_name == "update_steps" {
                        let plan_items = parse_antigravity_steps(&args);
                        let completed = plan_items
                            .iter()
                            .filter(|i| i.status == PlanItemStatus::Completed)
                            .count();
                        events.push(AgentEvent {
                            event_id,
                            schema_version: CURRENT_SCHEMA_VERSION,
                            agent: AgentKind::Antigravity,
                            host_app,
                            model: state.model.clone(),
                            session_id: session_id.clone(),
                            parent_session_id: None,
                            turn_id: None,
                            cwd: state.cwd.clone(),
                            repo_id: None,
                            branch: None,
                            source_pid: None,
                            event_type: EventType::PlanUpdate,
                            timestamp_ms,
                            duration_ms: None,
                            summary: format!("Plan update ({completed}/{})", plan_items.len()),
                            raw_tool: Some(tool_name.to_string()),
                            command_sig: None,
                            plan_items: Some(plan_items),
                            payload_json: json!({
                                "tool_call_id": call_id,
                                "args": args,
                            }),
                            ingest_channel: IngestChannel::Transcript,
                        });
                    } else {
                        let raw_cmd = args
                            .get("CommandLine")
                            .or_else(|| args.get("command"))
                            .and_then(Value::as_str);
                        let command_sig = raw_cmd.and_then(EtaPredictor::normalize_command);
                        if !call_id.is_empty() {
                            state
                                .pending_calls
                                .insert(call_id.to_string(), (tool_name.to_string(), command_sig.clone()));
                        }

                        let summary = build_antigravity_tool_summary(tool_name, &args);
                        events.push(AgentEvent {
                            event_id,
                            schema_version: CURRENT_SCHEMA_VERSION,
                            agent: AgentKind::Antigravity,
                            host_app,
                            model: state.model.clone(),
                            session_id: session_id.clone(),
                            parent_session_id: None,
                            turn_id: None,
                            cwd: state.cwd.clone(),
                            repo_id: None,
                            branch: None,
                            source_pid: None,
                            event_type: EventType::ToolStart,
                            timestamp_ms,
                            duration_ms: None,
                            summary,
                            raw_tool: Some(tool_name.to_string()),
                            command_sig,
                            plan_items: None,
                            payload_json: json!({
                                "tool_call_id": call_id,
                                "tool_name": tool_name,
                                "args": args,
                            }),
                            ingest_channel: IngestChannel::Transcript,
                        });
                    }
                }

                if tool_calls.is_empty() {
                    let response_text = obj
                        .get("response_text")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let stop_reason = obj.get("stop_reason").and_then(Value::as_str);

                    if !response_text.trim().is_empty() {
                        events.push(AgentEvent {
                            event_id: format!("ag:{session_id}:s{step_index}:text"),
                            schema_version: CURRENT_SCHEMA_VERSION,
                            agent: AgentKind::Antigravity,
                            host_app,
                            model: state.model.clone(),
                            session_id: session_id.clone(),
                            parent_session_id: None,
                            turn_id: None,
                            cwd: state.cwd.clone(),
                            repo_id: None,
                            branch: None,
                            source_pid: None,
                            event_type: EventType::AssistantText,
                            timestamp_ms,
                            duration_ms: None,
                            summary: truncate_summary(response_text, 160),
                            raw_tool: None,
                            command_sig: None,
                            plan_items: None,
                            payload_json: json!({
                                "response_text": response_text,
                                "stop_reason": stop_reason,
                            }),
                            ingest_channel: IngestChannel::Transcript,
                        });
                    }

                    if stop_reason.is_some_and(|r| r.eq_ignore_ascii_case("stop")) {
                        events.push(AgentEvent {
                            event_id: format!("ag:{session_id}:s{step_index}:turn_stop"),
                            schema_version: CURRENT_SCHEMA_VERSION,
                            agent: AgentKind::Antigravity,
                            host_app,
                            model: state.model.clone(),
                            session_id,
                            parent_session_id: None,
                            turn_id: None,
                            cwd: state.cwd.clone(),
                            repo_id: None,
                            branch: None,
                            source_pid: None,
                            event_type: EventType::TurnStop,
                            timestamp_ms,
                            duration_ms: None,
                            summary: "Turn completed".to_string(),
                            raw_tool: None,
                            command_sig: None,
                            plan_items: None,
                            payload_json: json!({ "stop_reason": stop_reason }),
                            ingest_channel: IngestChannel::Transcript,
                        });
                    }
                }
            }
            "TOOL_RESULT" => {
                let tool_call_id = obj
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let tool_name = obj
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let status = obj.get("status").and_then(Value::as_str).unwrap_or("ok");
                let exit_code = obj.get("exit_code").and_then(Value::as_i64);
                let duration_ms = obj.get("duration_ms").and_then(Value::as_u64);
                let output = obj.get("output").and_then(Value::as_str).unwrap_or("");

                let is_ok = status.eq_ignore_ascii_case("ok")
                    && exit_code.is_none_or(|code| code == 0);

                if tool_name.as_deref() == Some("update_steps") && is_ok {
                    if !tool_call_id.is_empty() {
                        state.pending_calls.remove(tool_call_id);
                    }
                    return Vec::new();
                }

                let pending = if !tool_call_id.is_empty() {
                    state.pending_calls.remove(tool_call_id)
                } else {
                    None
                };
                let (resolved_tool, command_sig) = match pending {
                    Some((t, sig)) => (tool_name.or(Some(t)), sig),
                    None => (tool_name, None),
                };

                let event_id = if !tool_call_id.is_empty() {
                    format!("ag:{session_id}:{tool_call_id}:end")
                } else {
                    format!("ag:{session_id}:s{step_index}:tr")
                };

                events.push(AgentEvent {
                    event_id,
                    schema_version: CURRENT_SCHEMA_VERSION,
                    agent: AgentKind::Antigravity,
                    host_app,
                    model: state.model.clone(),
                    session_id,
                    parent_session_id: None,
                    turn_id: None,
                    cwd: state.cwd.clone(),
                    repo_id: None,
                    branch: None,
                    source_pid: None,
                    event_type: if is_ok {
                        EventType::ToolEnd
                    } else {
                        EventType::ToolFail
                    },
                    timestamp_ms,
                    duration_ms,
                    summary: truncate_summary(output, 160),
                    raw_tool: resolved_tool,
                    command_sig,
                    plan_items: None,
                    payload_json: json!({
                        "tool_call_id": tool_call_id,
                        "status": status,
                        "exit_code": exit_code,
                        "output": truncate_summary(output, 512),
                    }),
                    ingest_channel: IngestChannel::Transcript,
                });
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
}

impl TranscriptAdapter for AntigravityAdapter {
    fn agent_kind(&self) -> AgentKind {
        AgentKind::Antigravity
    }

    fn name(&self) -> &'static str {
        "antigravity"
    }

    fn matches_path(&self, path: &Path) -> bool {
        let is_jsonl = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"));
        if !is_jsonl {
            return false;
        }
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let path_str = path.to_string_lossy();
        file_name == "transcript.jsonl"
            || file_name == "transcript_full.jsonl"
            || path_str.contains("antigravity")
            || path_str.contains("jetski")
    }

    fn parse_line(&self, line: &str, ctx: &ParseContext) -> Vec<AgentEvent> {
        let mut state = AntigravityState::default();
        self.parse_line_with_state(line, ctx, &mut state)
    }

    fn parse_lines(&self, content: &str, ctx: &ParseContext) -> Vec<AgentEvent> {
        let mut state = AntigravityState::default();
        let mut out = Vec::new();
        for line in content.lines() {
            if !line.trim().is_empty() {
                out.extend(self.parse_line_with_state(line, ctx, &mut state));
            }
        }
        out
    }
}

fn infer_antigravity_host_app(ctx: &ParseContext) -> HostApp {
    if let Some(hint) = ctx.host_app_hint {
        return hint;
    }
    if let Some(path) = &ctx.source_path {
        let s = path.to_string_lossy().to_ascii_lowercase();
        if s.contains("antigravity-ide") {
            return HostApp::AntigravityIde;
        }
        if s.contains("antigravity-cli") {
            return HostApp::Terminal;
        }
        if s.contains("antigravity") || s.contains("jetski") {
            return HostApp::AntigravityApp;
        }
    }
    HostApp::Unknown
}

fn parse_antigravity_steps(args: &Value) -> Vec<PlanItem> {
    let Some(steps) = args.get("steps").and_then(Value::as_array) else {
        return Vec::new();
    };
    steps
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let obj = item.as_object()?;
            let id = obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("s{}", i + 1));
            let label = obj
                .get("title")
                .or_else(|| obj.get("label"))
                .or_else(|| obj.get("step"))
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
        .collect()
}

fn build_antigravity_tool_summary(tool_name: &str, args: &Value) -> String {
    if let Some(cmd) = args
        .get("CommandLine")
        .or_else(|| args.get("command"))
        .and_then(Value::as_str)
    {
        return truncate_summary(&format!("{tool_name}: {cmd}"), 120);
    }
    if let Some(fp) = args
        .get("AbsolutePath")
        .or_else(|| args.get("TargetFile"))
        .and_then(Value::as_str)
    {
        return format!("{tool_name} {}", short_path_label(fp));
    }
    tool_name.to_string()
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
    fn parses_antigravity_transcript_fixture() {
        let path = fixture_path("antigravity/transcript.jsonl");
        let content = fs::read_to_string(&path).unwrap();
        let adapter = AntigravityAdapter::new();
        let events = adapter.parse_lines(
            &content,
            &ParseContext {
                source_path: Some(path),
                ..Default::default()
            },
        );

        // 1 PromptSubmit + 4 PlanUpdate + 3 ToolStart + 3 ToolEnd + 1 AssistantText + 1 TurnStop = 13
        assert_eq!(events.len(), 13);
        assert_eq!(events[0].session_id, "ag-conv-8841f0a2-3b1e");
        assert_eq!(events[0].event_type, EventType::PromptSubmit);
        // Top-level cwd is omitted initially until run_command supplies Cwd
        assert!(events[0].cwd.is_none());

        let plan_updates: Vec<_> = events
            .iter()
            .filter(|e| e.event_type == EventType::PlanUpdate)
            .collect();
        assert_eq!(plan_updates.len(), 4);
        assert_eq!(plan_updates[0].plan_items.as_ref().unwrap().len(), 3);

        let run_cmd_end = events
            .iter()
            .find(|e| e.event_type == EventType::ToolEnd && e.raw_tool.as_deref() == Some("run_command"))
            .expect("run_command ToolEnd");
        assert_eq!(run_cmd_end.duration_ms, Some(16_500));
        assert_eq!(run_cmd_end.cwd.as_deref(), Some("/home/dev/workspace/deepdeep"));
        assert!(run_cmd_end
            .command_sig
            .as_deref()
            .is_some_and(|sig| sig.starts_with("pnpm")));

        assert_eq!(events.last().unwrap().event_type, EventType::TurnStop);
    }
}
