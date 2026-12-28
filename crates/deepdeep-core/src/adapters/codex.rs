//! Defensive Codex (CLI & Desktop) rollout JSONL adapter and `session_index.jsonl` parser.
//!
//! Handles `session_meta`, `turn_context`, `event_msg` (`task_started`, `user_message`,
//! `task_complete`), `response_item` (`function_call` / `function_call_output`,
//! `custom_tool_call` / `custom_tool_call_output`, assistant `message`), plus canonical
//! rollout ID extraction for active-vs-archived deduplication.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::adapters::{
    extract_exit_code_from_text, extract_wall_time_ms_from_text, parse_timestamp_ms,
    truncate_summary, ParseContext, TranscriptAdapter, MAX_TRANSCRIPT_LINE_BYTES,
};
use crate::event::{
    now_utc_ms, AgentEvent, AgentKind, EventType, HostApp, IngestChannel, PlanItem, PlanItemStatus,
    CURRENT_SCHEMA_VERSION,
};
use crate::predictor::EtaPredictor;

/// Entry parsed from `$CODEX_HOME/session_index.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CodexSessionIndexEntry {
    pub id: String,
    #[serde(default)]
    pub thread_name: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub rollout_path: Option<String>,
}

#[derive(Debug, Default)]
struct CodexRolloutState {
    session_id: Option<String>,
    cwd: Option<String>,
    model: Option<String>,
    branch: Option<String>,
    turn_id: Option<String>,
    host_app: Option<HostApp>,
    plan_call_ids: HashSet<String>,
    pending_calls: HashMap<String, (String, Option<String>, i64)>,
}

/// Stateful per-file Codex rollout parser preserving `session_meta`, `turn_context`,
/// `task_started`, and pending tool call state across incremental polls.
#[derive(Debug, Default)]
pub struct CodexParser {
    state: CodexRolloutState,
}

impl CodexParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Seeds session metadata (`session_id`, `cwd`, `model`, `branch`, `host_app`) from the
    /// header lines of `path` without emitting duplicate events (used when resuming mid-file).
    pub fn seed_from_file_header(&mut self, path: &Path, ctx: &ParseContext) {
        let Ok(file) = File::open(path) else {
            return;
        };
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        let adapter = CodexAdapter::new();

        for _ in 0..16 {
            line.clear();
            let Ok(bytes) = (&mut reader)
                .take(MAX_TRANSCRIPT_LINE_BYTES as u64)
                .read_line(&mut line)
            else {
                break;
            };
            if bytes == 0 {
                break;
            }
            if let Ok(val) = serde_json::from_str::<Value>(line.trim()) {
                let kind = val.get("type").and_then(Value::as_str);
                if matches!(kind, Some("session_meta" | "turn_context")) {
                    let _ = adapter.parse_line_with_state(&line, ctx, &mut self.state);
                }
            }
        }
    }

    pub fn parse_line(&mut self, line: &str, ctx: &ParseContext) -> Vec<AgentEvent> {
        CodexAdapter::new().parse_line_with_state(line, ctx, &mut self.state)
    }
}

/// Defensive parser for Codex CLI / Desktop rollout JSONL files.
#[derive(Debug, Default)]
pub struct CodexAdapter;

impl CodexAdapter {
    pub fn new() -> Self {
        Self
    }

    fn parse_line_with_state(
        &self,
        line: &str,
        ctx: &ParseContext,
        state: &mut CodexRolloutState,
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
        let timestamp_ms = parse_timestamp_ms(obj.get("timestamp")).unwrap_or_else(now_utc_ms);
        let payload = obj.get("payload").and_then(Value::as_object);

        let mut events = Vec::new();

        match entry_type {
            "session_meta" => {
                let Some(p) = payload else {
                    return Vec::new();
                };
                if let Some(id) = p.get("id").and_then(Value::as_str) {
                    state.session_id = Some(id.to_string());
                }
                if let Some(cwd) = p.get("cwd").and_then(Value::as_str) {
                    state.cwd = Some(cwd.to_string());
                }
                if let Some(model) = p.get("model").and_then(Value::as_str) {
                    state.model = Some(model.to_string());
                }
                if let Some(branch) = p
                    .get("git")
                    .and_then(|g| g.get("branch"))
                    .and_then(Value::as_str)
                {
                    state.branch = Some(branch.to_string());
                }
                let originator = p.get("originator").and_then(Value::as_str).unwrap_or("");
                state.host_app = Some(if originator.to_ascii_lowercase().contains("desktop") {
                    HostApp::CodexDesktop
                } else {
                    ctx.host_app_hint.unwrap_or(HostApp::Terminal)
                });

                let session_id = current_session_id(state, ctx);
                events.push(AgentEvent {
                    event_id: format!("codex:{session_id}:session_meta"),
                    schema_version: CURRENT_SCHEMA_VERSION,
                    agent: AgentKind::Codex,
                    host_app: current_host_app(state, ctx),
                    model: state.model.clone(),
                    session_id,
                    parent_session_id: None,
                    turn_id: state.turn_id.clone(),
                    cwd: state.cwd.clone(),
                    repo_id: None,
                    branch: state.branch.clone(),
                    source_pid: None,
                    event_type: EventType::SessionStart,
                    timestamp_ms,
                    duration_ms: None,
                    summary: "Codex session started".to_string(),
                    raw_tool: None,
                    command_sig: None,
                    plan_items: None,
                    payload_json: Value::Object(p.clone()),
                    ingest_channel: IngestChannel::Transcript,
                });
            }
            "turn_context" => {
                if let Some(p) = payload {
                    if let Some(cwd) = p.get("cwd").and_then(Value::as_str) {
                        state.cwd = Some(cwd.to_string());
                    }
                    if let Some(model) = p.get("model").and_then(Value::as_str) {
                        state.model = Some(model.to_string());
                    }
                }
            }
            "event_msg" => {
                let Some(p) = payload else {
                    return Vec::new();
                };
                let msg_type = p.get("type").and_then(Value::as_str).unwrap_or("");
                let session_id = current_session_id(state, ctx);
                match msg_type {
                    "task_started" => {
                        if let Some(tid) = p.get("turn_id").and_then(Value::as_str) {
                            state.turn_id = Some(tid.to_string());
                        }
                    }
                    "user_message" => {
                        let msg = p
                            .get("message")
                            .or_else(|| p.get("text"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        events.push(AgentEvent {
                            event_id: format!("codex:{session_id}:{timestamp_ms}:prompt"),
                            schema_version: CURRENT_SCHEMA_VERSION,
                            agent: AgentKind::Codex,
                            host_app: current_host_app(state, ctx),
                            model: state.model.clone(),
                            session_id,
                            parent_session_id: None,
                            turn_id: state.turn_id.clone(),
                            cwd: state.cwd.clone(),
                            repo_id: None,
                            branch: state.branch.clone(),
                            source_pid: None,
                            event_type: EventType::PromptSubmit,
                            timestamp_ms,
                            duration_ms: None,
                            summary: truncate_summary(msg, 160),
                            raw_tool: None,
                            command_sig: None,
                            plan_items: None,
                            payload_json: json!({ "prompt": msg }),
                            ingest_channel: IngestChannel::Transcript,
                        });
                    }
                    "task_complete" => {
                        if let Some(tid) = p.get("turn_id").and_then(Value::as_str) {
                            state.turn_id = Some(tid.to_string());
                        }
                        let msg = p
                            .get("last_agent_message")
                            .and_then(Value::as_str)
                            .unwrap_or("Codex turn completed");
                        events.push(AgentEvent {
                            event_id: format!("codex:{session_id}:{timestamp_ms}:turn_stop"),
                            schema_version: CURRENT_SCHEMA_VERSION,
                            agent: AgentKind::Codex,
                            host_app: current_host_app(state, ctx),
                            model: state.model.clone(),
                            session_id,
                            parent_session_id: None,
                            turn_id: state.turn_id.clone(),
                            cwd: state.cwd.clone(),
                            repo_id: None,
                            branch: state.branch.clone(),
                            source_pid: None,
                            event_type: EventType::TurnStop,
                            timestamp_ms,
                            duration_ms: None,
                            summary: truncate_summary(msg, 160),
                            raw_tool: None,
                            command_sig: None,
                            plan_items: None,
                            payload_json: Value::Object(p.clone()),
                            ingest_channel: IngestChannel::Transcript,
                        });
                    }
                    _ => {}
                }
            }
            "response_item" => {
                let Some(p) = payload else {
                    return Vec::new();
                };
                let item_type = p.get("type").and_then(Value::as_str).unwrap_or("");
                let session_id = current_session_id(state, ctx);

                match item_type {
                    "function_call" => {
                        let name = p.get("name").and_then(Value::as_str).unwrap_or("function");
                        let call_id = p.get("call_id").and_then(Value::as_str).unwrap_or("");
                        let args_val = parse_maybe_json_string(p.get("arguments"));

                        let event_id = if !call_id.is_empty() {
                            format!("codex:{session_id}:{call_id}:start")
                        } else {
                            format!("codex:{session_id}:{timestamp_ms}:fc:{name}")
                        };

                        if name == "update_plan" {
                            if !call_id.is_empty() {
                                state.plan_call_ids.insert(call_id.to_string());
                            }
                            let plan_items = parse_codex_plan_items(&args_val);
                            let completed = plan_items
                                .iter()
                                .filter(|i| i.status == PlanItemStatus::Completed)
                                .count();
                            let summary = format!("Plan update ({completed}/{})", plan_items.len());
                            events.push(AgentEvent {
                                event_id,
                                schema_version: CURRENT_SCHEMA_VERSION,
                                agent: AgentKind::Codex,
                                host_app: current_host_app(state, ctx),
                                model: state.model.clone(),
                                session_id,
                                parent_session_id: None,
                                turn_id: state.turn_id.clone(),
                                cwd: state.cwd.clone(),
                                repo_id: None,
                                branch: state.branch.clone(),
                                source_pid: None,
                                event_type: EventType::PlanUpdate,
                                timestamp_ms,
                                duration_ms: None,
                                summary,
                                raw_tool: Some(name.to_string()),
                                command_sig: None,
                                plan_items: Some(plan_items),
                                payload_json: json!({
                                    "call_id": call_id,
                                    "arguments": args_val,
                                }),
                                ingest_channel: IngestChannel::Transcript,
                            });
                        } else {
                            let raw_cmd = args_val
                                .get("command")
                                .and_then(Value::as_str)
                                .or_else(|| args_val.get("cmd").and_then(Value::as_str));
                            let command_sig = raw_cmd.and_then(EtaPredictor::normalize_command);
                            if let Some(workdir) = args_val.get("workdir").and_then(Value::as_str) {
                                if state.cwd.is_none() {
                                    state.cwd = Some(workdir.to_string());
                                }
                            }
                            if !call_id.is_empty() {
                                state.pending_calls.insert(
                                    call_id.to_string(),
                                    (name.to_string(), command_sig.clone(), timestamp_ms),
                                );
                            }
                            let summary = raw_cmd
                                .map(|c| truncate_summary(&format!("{name}: {c}"), 120))
                                .unwrap_or_else(|| name.to_string());
                            events.push(AgentEvent {
                                event_id,
                                schema_version: CURRENT_SCHEMA_VERSION,
                                agent: AgentKind::Codex,
                                host_app: current_host_app(state, ctx),
                                model: state.model.clone(),
                                session_id,
                                parent_session_id: None,
                                turn_id: state.turn_id.clone(),
                                cwd: state.cwd.clone(),
                                repo_id: None,
                                branch: state.branch.clone(),
                                source_pid: None,
                                event_type: EventType::ToolStart,
                                timestamp_ms,
                                duration_ms: None,
                                summary,
                                raw_tool: Some(name.to_string()),
                                command_sig,
                                plan_items: None,
                                payload_json: json!({
                                    "call_id": call_id,
                                    "tool_name": name,
                                    "arguments": args_val,
                                }),
                                ingest_channel: IngestChannel::Transcript,
                            });
                        }
                    }
                    "function_call_output" => {
                        let call_id = p.get("call_id").and_then(Value::as_str).unwrap_or("");
                        let output_str = p.get("output").and_then(Value::as_str).unwrap_or("");
                        if (!call_id.is_empty() && state.plan_call_ids.remove(call_id))
                            || output_str.trim() == "Plan updated"
                        {
                            return Vec::new();
                        }

                        let pending = if !call_id.is_empty() {
                            state.pending_calls.remove(call_id)
                        } else {
                            None
                        };
                        let exit_code = extract_exit_code_from_text(output_str);
                        let wall_ms = extract_wall_time_ms_from_text(output_str);
                        let (raw_tool, command_sig, duration_ms) = match pending {
                            Some((tool, sig, started)) => (
                                Some(tool),
                                sig,
                                wall_ms.or_else(|| {
                                    Some(timestamp_ms.saturating_sub(started).max(0) as u64)
                                }),
                            ),
                            None => (None, None, wall_ms),
                        };

                        let event_type = if exit_code.is_some_and(|code| code != 0) {
                            EventType::ToolFail
                        } else {
                            EventType::ToolEnd
                        };
                        let event_id = if !call_id.is_empty() {
                            format!("codex:{session_id}:{call_id}:end")
                        } else {
                            format!("codex:{session_id}:{timestamp_ms}:fco")
                        };
                        events.push(AgentEvent {
                            event_id,
                            schema_version: CURRENT_SCHEMA_VERSION,
                            agent: AgentKind::Codex,
                            host_app: current_host_app(state, ctx),
                            model: state.model.clone(),
                            session_id,
                            parent_session_id: None,
                            turn_id: state.turn_id.clone(),
                            cwd: state.cwd.clone(),
                            repo_id: None,
                            branch: state.branch.clone(),
                            source_pid: None,
                            event_type,
                            timestamp_ms,
                            duration_ms,
                            summary: truncate_summary(output_str, 160),
                            raw_tool,
                            command_sig,
                            plan_items: None,
                            payload_json: json!({
                                "call_id": call_id,
                                "exit_code": exit_code,
                                "output": truncate_summary(output_str, 512),
                            }),
                            ingest_channel: IngestChannel::Transcript,
                        });
                    }
                    "custom_tool_call" => {
                        let name = p
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("custom_tool");
                        let call_id = p.get("call_id").and_then(Value::as_str).unwrap_or("");
                        let input = p.get("input").and_then(Value::as_str).unwrap_or("");
                        if !call_id.is_empty() {
                            state
                                .pending_calls
                                .insert(call_id.to_string(), (name.to_string(), None, timestamp_ms));
                        }
                        let event_id = if !call_id.is_empty() {
                            format!("codex:{session_id}:{call_id}:start")
                        } else {
                            format!("codex:{session_id}:{timestamp_ms}:ctc:{name}")
                        };
                        let summary = extract_patch_file_summary(name, input);
                        events.push(AgentEvent {
                            event_id,
                            schema_version: CURRENT_SCHEMA_VERSION,
                            agent: AgentKind::Codex,
                            host_app: current_host_app(state, ctx),
                            model: state.model.clone(),
                            session_id,
                            parent_session_id: None,
                            turn_id: state.turn_id.clone(),
                            cwd: state.cwd.clone(),
                            repo_id: None,
                            branch: state.branch.clone(),
                            source_pid: None,
                            event_type: EventType::ToolStart,
                            timestamp_ms,
                            duration_ms: None,
                            summary,
                            raw_tool: Some(name.to_string()),
                            command_sig: None,
                            plan_items: None,
                            payload_json: json!({
                                "call_id": call_id,
                                "tool_name": name,
                                "input_preview": truncate_summary(input, 512),
                            }),
                            ingest_channel: IngestChannel::Transcript,
                        });
                    }
                    "custom_tool_call_output" => {
                        let call_id = p.get("call_id").and_then(Value::as_str).unwrap_or("");
                        let output_val = parse_maybe_json_string(p.get("output"));
                        let meta = output_val.get("metadata");
                        let exit_code = meta
                            .and_then(|m| m.get("exit_code"))
                            .and_then(Value::as_i64)
                            .map(|v| v as i32);
                        let dur_from_meta = meta
                            .and_then(|m| m.get("duration_seconds"))
                            .and_then(Value::as_f64)
                            .map(|s| (s.max(0.0) * 1000.0).round() as u64);

                        let pending = if !call_id.is_empty() {
                            state.pending_calls.remove(call_id)
                        } else {
                            None
                        };
                        let (raw_tool, command_sig, duration_ms) = match pending {
                            Some((tool, sig, started)) => (
                                Some(tool),
                                sig,
                                dur_from_meta.or_else(|| {
                                    Some(timestamp_ms.saturating_sub(started).max(0) as u64)
                                }),
                            ),
                            None => (None, None, dur_from_meta),
                        };

                        let text = output_val
                            .get("output")
                            .and_then(Value::as_str)
                            .or_else(|| p.get("output").and_then(Value::as_str))
                            .unwrap_or("Custom tool finished");
                        let event_id = if !call_id.is_empty() {
                            format!("codex:{session_id}:{call_id}:end")
                        } else {
                            format!("codex:{session_id}:{timestamp_ms}:ctco")
                        };
                        events.push(AgentEvent {
                            event_id,
                            schema_version: CURRENT_SCHEMA_VERSION,
                            agent: AgentKind::Codex,
                            host_app: current_host_app(state, ctx),
                            model: state.model.clone(),
                            session_id,
                            parent_session_id: None,
                            turn_id: state.turn_id.clone(),
                            cwd: state.cwd.clone(),
                            repo_id: None,
                            branch: state.branch.clone(),
                            source_pid: None,
                            event_type: if exit_code.is_some_and(|c| c != 0) {
                                EventType::ToolFail
                            } else {
                                EventType::ToolEnd
                            },
                            timestamp_ms,
                            duration_ms,
                            summary: truncate_summary(text, 160),
                            raw_tool,
                            command_sig,
                            plan_items: None,
                            payload_json: json!({
                                "call_id": call_id,
                                "exit_code": exit_code,
                                "output": output_val,
                            }),
                            ingest_channel: IngestChannel::Transcript,
                        });
                    }
                    "message"
                        if p.get("role").and_then(Value::as_str) == Some("assistant") =>
                    {
                        let text = p
                            .get("content")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|b| b.get("text").and_then(Value::as_str))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .unwrap_or_default();
                        if !text.trim().is_empty() {
                            events.push(AgentEvent {
                                event_id: format!("codex:{session_id}:{timestamp_ms}:msg"),
                                schema_version: CURRENT_SCHEMA_VERSION,
                                agent: AgentKind::Codex,
                                host_app: current_host_app(state, ctx),
                                model: state.model.clone(),
                                session_id,
                                parent_session_id: None,
                                turn_id: state.turn_id.clone(),
                                cwd: state.cwd.clone(),
                                repo_id: None,
                                branch: state.branch.clone(),
                                source_pid: None,
                                event_type: EventType::AssistantText,
                                timestamp_ms,
                                duration_ms: None,
                                summary: truncate_summary(&text, 160),
                                raw_tool: None,
                                command_sig: None,
                                plan_items: None,
                                payload_json: json!({ "text": text }),
                                ingest_channel: IngestChannel::Transcript,
                            });
                        }
                    }
                    _ => {}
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
}

impl TranscriptAdapter for CodexAdapter {
    fn agent_kind(&self) -> AgentKind {
        AgentKind::Codex
    }

    fn name(&self) -> &'static str {
        "codex"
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
        if file_name == "session_index.jsonl" {
            return false;
        }
        let path_str = path.to_string_lossy();
        file_name.starts_with("rollout-")
            || path_str.contains(".codex")
            || path_str.contains("archived_sessions")
            || path_str.contains("/codex/")
            || path_str.contains("\\codex\\")
    }

    fn parse_line(&self, line: &str, ctx: &ParseContext) -> Vec<AgentEvent> {
        let mut state = CodexRolloutState::default();
        self.parse_line_with_state(line, ctx, &mut state)
    }

    fn parse_lines(&self, content: &str, ctx: &ParseContext) -> Vec<AgentEvent> {
        let mut state = CodexRolloutState::default();
        let mut out = Vec::new();
        for line in content.lines() {
            if !line.trim().is_empty() {
                out.extend(self.parse_line_with_state(line, ctx, &mut state));
            }
        }
        out
    }
}

/// Extracts the canonical Codex rollout ID from the file header (`session_meta.payload.id`),
/// falling back to the filename stem if no `session_meta` line is present.
pub fn extract_codex_rollout_id(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();

    for _ in 0..16 {
        line.clear();
        let bytes = (&mut reader)
            .take(MAX_TRANSCRIPT_LINE_BYTES as u64)
            .read_line(&mut line)
            .ok()?;
        if bytes == 0 {
            break;
        }
        if let Ok(val) = serde_json::from_str::<Value>(line.trim()) {
            if val.get("type").and_then(Value::as_str) == Some("session_meta") {
                if let Some(id) = val
                    .get("payload")
                    .and_then(|p| p.get("id"))
                    .and_then(Value::as_str)
                {
                    if !id.is_empty() {
                        return Some(id.to_string());
                    }
                }
            }
        }
    }

    path.file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_string)
}

/// Parses `$CODEX_HOME/session_index.jsonl`, deduplicating rows by canonical `id` (keeping the
/// most recently updated entry per session ID).
pub fn parse_session_index(content: &str) -> Vec<CodexSessionIndexEntry> {
    let mut by_id: HashMap<String, CodexSessionIndexEntry> = HashMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<CodexSessionIndexEntry>(trimmed) else {
            continue;
        };
        let replace = match by_id.get(&entry.id) {
            None => true,
            Some(prev) => entry.updated_at >= prev.updated_at,
        };
        if replace {
            by_id.insert(entry.id.clone(), entry);
        }
    }
    let mut out: Vec<_> = by_id.into_values().collect();
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(&b.id)));
    out
}

fn current_session_id(state: &CodexRolloutState, ctx: &ParseContext) -> String {
    state
        .session_id
        .clone()
        .or_else(|| ctx.default_session_id.clone())
        .unwrap_or_else(|| "codex-unknown".to_string())
}

fn current_host_app(state: &CodexRolloutState, ctx: &ParseContext) -> HostApp {
    state
        .host_app
        .or(ctx.host_app_hint)
        .unwrap_or(HostApp::Terminal)
}

fn parse_maybe_json_string(val: Option<&Value>) -> Value {
    match val {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::String(s.clone())),
        Some(other) => other.clone(),
        None => Value::Null,
    }
}

fn parse_codex_plan_items(args: &Value) -> Vec<PlanItem> {
    let Some(plan) = args.get("plan").and_then(Value::as_array) else {
        return Vec::new();
    };
    plan.iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let obj = item.as_object()?;
            let label = obj
                .get("step")
                .or_else(|| obj.get("title"))
                .or_else(|| obj.get("label"))
                .and_then(Value::as_str)?
                .to_string();
            let status = obj
                .get("status")
                .and_then(Value::as_str)
                .map(PlanItemStatus::from_str_loose)
                .unwrap_or(PlanItemStatus::Pending);
            Some(PlanItem {
                id: format!("step_{}", i + 1),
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

fn extract_patch_file_summary(tool_name: &str, input: &str) -> String {
    for line in input.lines() {
        for prefix in ["*** Update File:", "*** Add File:", "*** Delete File:"] {
            if let Some(rest) = line.strip_prefix(prefix) {
                return format!("{tool_name} {}", rest.trim());
            }
        }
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
    fn parses_codex_rollout_and_dedups_archived_copy() {
        let active_path = fixture_path("codex/rollout-2026-12-26T09-10-00-abc123.jsonl");
        let archived_path = fixture_path("codex/archived_rollout_dup.jsonl");

        assert_eq!(
            extract_codex_rollout_id(&active_path).as_deref(),
            Some("019403aa-1234-7000-8000-000000abc123")
        );
        assert_eq!(
            extract_codex_rollout_id(&archived_path).as_deref(),
            Some("019403aa-1234-7000-8000-000000abc123")
        );

        let adapter = CodexAdapter::new();
        let active_events =
            adapter.parse_lines(&fs::read_to_string(&active_path).unwrap(), &ParseContext::default());
        let archived_events = adapter.parse_lines(
            &fs::read_to_string(&archived_path).unwrap(),
            &ParseContext::default(),
        );

        // 1 SessionStart + 1 PromptSubmit + 4 PlanUpdate + 4 ToolStart + 4 ToolEnd + 1 AssistantText + 1 TurnStop = 16
        assert_eq!(active_events.len(), 16);
        assert_eq!(active_events, archived_events);

        assert_eq!(
            active_events[0].session_id,
            "019403aa-1234-7000-8000-000000abc123"
        );
        assert_eq!(active_events[0].model.as_deref(), Some("gpt-5-codex"));
        assert_eq!(
            active_events[0].branch.as_deref(),
            Some("fix/auth-token-expiry")
        );

        let pytest_end = active_events
            .iter()
            .find(|e| {
                e.event_type == EventType::ToolEnd
                    && e.command_sig
                        .as_deref()
                        .is_some_and(|sig| sig.starts_with("pytest"))
            })
            .expect("pytest tool_end event");
        assert_eq!(pytest_end.duration_ms, Some(18_400));

        // Verify session_index.jsonl deduplication (3 lines -> 2 unique IDs)
        let index_raw = fs::read_to_string(fixture_path("codex/session_index.jsonl")).unwrap();
        let index = parse_session_index(&index_raw);
        assert_eq!(index.len(), 2);
        let latest = index
            .iter()
            .find(|e| e.id == "019403aa-1234-7000-8000-000000abc123")
            .unwrap();
        assert!(latest.archived);
    }
}
