//! Generic local HTTP Ingest API (`POST http://127.0.0.1:<port>/v1/events`) payload parser.
//!
//! Accepts single event objects or arrays matching DESIGN.md Section 3.2 (including Orca
//! parallel git worktree events and native Claude Code / Codex / Antigravity hook callbacks).

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::adapters::{truncate_summary, AdapterError};
use crate::collector::correlator::resolve_git_worktree;
use crate::event::{
    now_utc_ms, AgentEvent, AgentKind, EventType, HostApp, IngestChannel, PlanItem,
    CURRENT_SCHEMA_VERSION,
};
use crate::predictor::EtaPredictor;

/// Wire payload accepted by `POST /v1/events` (unknown fields are silently ignored).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HttpIngestPayload {
    #[serde(default)]
    pub schema_version: Option<u16>,
    #[serde(default)]
    pub event_id: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub host_app: Option<String>,
    pub agent: String,
    #[serde(default)]
    pub model: Option<String>,
    pub session_id: String,
    #[serde(default)]
    pub parent_session_id: Option<String>,
    #[serde(default)]
    pub turn_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub repo_id: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub source_pid: Option<u32>,
    pub event_type: String,
    #[serde(default)]
    pub timestamp_ms: Option<i64>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub plan_items: Option<Vec<PlanItem>>,
    #[serde(default)]
    pub payload: Option<Value>,
}

impl HttpIngestPayload {
    /// Normalizes a raw HTTP ingest payload into a canonical [`AgentEvent`].
    pub fn into_agent_event(self, redact: bool) -> Result<AgentEvent, AdapterError> {
        if self.session_id.trim().is_empty() {
            return Err(AdapterError::MissingField("session_id"));
        }
        let event_type = EventType::from_str_loose(&self.event_type).ok_or_else(|| {
            AdapterError::MalformedPayload(format!("unknown event_type {:?}", self.event_type))
        })?;

        let payload_json = self
            .payload
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
        let timestamp_ms = self.timestamp_ms.unwrap_or_else(now_utc_ms);

        let raw_tool = payload_json
            .get("tool_name")
            .or_else(|| payload_json.get("tool"))
            .and_then(Value::as_str)
            .map(str::to_string);

        let raw_command = payload_json
            .get("command")
            .or_else(|| payload_json.get("cmd"))
            .and_then(Value::as_str);
        let command_sig = raw_command.and_then(EtaPredictor::normalize_command);

        let summary = payload_json
            .get("title")
            .or_else(|| payload_json.get("prompt"))
            .or_else(|| payload_json.get("message"))
            .or_else(|| payload_json.get("reason"))
            .and_then(Value::as_str)
            .map(|s| truncate_summary(s, 160))
            .or_else(|| raw_tool.clone())
            .unwrap_or_else(|| event_type.as_str().to_string());

        let ingest_channel = match self.source.as_deref() {
            Some(src) if src.to_ascii_lowercase().contains("hook") => IngestChannel::Hook,
            Some(src) if src.to_ascii_lowercase().contains("sim") => IngestChannel::Simulator,
            _ => IngestChannel::HttpApi,
        };

        let mut repo_id = self.repo_id;
        let mut branch = self.branch;
        if (repo_id.is_none() || branch.is_none()) && self.cwd.is_some() {
            if let Some(wt) = self
                .cwd
                .as_deref()
                .and_then(|c| resolve_git_worktree(Path::new(c)))
            {
                if repo_id.is_none() {
                    repo_id = Some(wt.repo_id);
                }
                if branch.is_none() {
                    branch = wt.branch;
                }
            }
        }

        let event_id = self
            .event_id
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| format!("http_{}", Uuid::new_v4()));

        let mut event = AgentEvent {
            event_id,
            schema_version: self.schema_version.unwrap_or(CURRENT_SCHEMA_VERSION),
            agent: AgentKind::from_str_loose(&self.agent),
            host_app: self
                .host_app
                .as_deref()
                .map(HostApp::from_str_loose)
                .unwrap_or(HostApp::Unknown),
            model: self.model,
            session_id: self.session_id,
            parent_session_id: self.parent_session_id,
            turn_id: self.turn_id,
            cwd: self.cwd,
            repo_id,
            branch,
            source_pid: self.source_pid,
            event_type,
            timestamp_ms,
            duration_ms: self.duration_ms,
            summary,
            raw_tool,
            command_sig,
            plan_items: self.plan_items,
            payload_json,
            ingest_channel,
        };

        if redact {
            event.redact_in_place();
        }
        Ok(event)
    }
}

/// Parses a single JSON HTTP ingest payload into a canonical [`AgentEvent`].
pub fn parse_http_event(raw_json: &str, redact: bool) -> Result<AgentEvent, AdapterError> {
    let payload: HttpIngestPayload = serde_json::from_str(raw_json)?;
    payload.into_agent_event(redact)
}

/// Parses either a JSON array of HTTP ingest payloads or a single JSON payload object.
pub fn parse_http_events_batch(
    raw_json: &str,
    redact: bool,
) -> Result<Vec<AgentEvent>, AdapterError> {
    let value: Value = serde_json::from_str(raw_json)?;
    match value {
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let payload: HttpIngestPayload = serde_json::from_value(item)?;
                out.push(payload.into_agent_event(redact)?);
            }
            Ok(out)
        }
        Value::Object(_) => {
            let payload: HttpIngestPayload = serde_json::from_value(value)?;
            Ok(vec![payload.into_agent_event(redact)?])
        }
        _ => Err(AdapterError::MalformedPayload(
            "expected JSON object or array".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::fs;
    use std::path::PathBuf;

    fn fixture_path(rel: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(rel)
    }

    #[test]
    fn parses_orca_three_worktree_http_fixture() {
        let raw = fs::read_to_string(fixture_path("orca/http_events_worktree.json")).unwrap();
        let events = parse_http_events_batch(&raw, true).unwrap();

        assert_eq!(events.len(), 24);
        assert!(events.iter().all(|e| e.host_app == HostApp::Orca));
        assert!(events
            .iter()
            .all(|e| e.repo_id.as_deref() == Some("bernardleex526/deepdeep")));
        assert!(events.iter().all(|e| e.ingest_channel == IngestChannel::Hook));

        let sessions: HashSet<_> = events.iter().map(|e| e.session_id.as_str()).collect();
        assert_eq!(sessions.len(), 3);
        assert!(sessions.contains("sess_orca_hud_01"));
        assert!(sessions.contains("sess_orca_eta_02"));
        assert!(sessions.contains("sess_orca_ci_03"));

        let branches: HashSet<_> = events
            .iter()
            .filter_map(|e| e.branch.as_deref())
            .collect();
        assert!(branches.contains("feat/hud"));
        assert!(branches.contains("fix/eta"));
        assert!(branches.contains("chore/ci"));

        let approval = events
            .iter()
            .find(|e| e.event_type == EventType::PermissionRequest)
            .expect("permission_request event");
        assert_eq!(approval.session_id, "sess_orca_eta_02");
        assert_eq!(approval.command_sig.as_deref(), Some("cargo test"));
    }

    #[test]
    fn rejects_invalid_http_payload_and_redacts_secrets() {
        let err = parse_http_event(
            r#"{"agent":"claude_code","session_id":"","event_type":"tool_start"}"#,
            true,
        );
        assert!(matches!(err, Err(AdapterError::MissingField("session_id"))));

        let fake_tok = format!("{}_{}", "ghp", "abcdefghijklmnopqrstuvwxyz123456");
        let raw_payload = format!(
            r#"{{"agent":"custom_bot","session_id":"s1","event_type":"prompt_submit","payload":{{"prompt":"Token {fake_tok}","extra_unknown":42}}}}"#
        );
        let ev = parse_http_event(&raw_payload, true).unwrap();
        assert_eq!(ev.ingest_channel, IngestChannel::HttpApi);
        assert!(!ev.summary.contains("ghp_"));
        assert!(ev.summary.contains("[REDACTED]"));
    }
}
