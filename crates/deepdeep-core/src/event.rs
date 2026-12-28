use std::borrow::Cow;
use std::fmt;
use std::sync::OnceLock;

use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Current canonical event schema version.
pub const CURRENT_SCHEMA_VERSION: u16 = 1;

/// Returns the current UTC timestamp in milliseconds.
pub fn now_utc_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn default_schema_version() -> u16 {
    CURRENT_SCHEMA_VERSION
}

fn default_payload_json() -> Value {
    Value::Object(serde_json::Map::new())
}

/// Supported external AI coding agent kinds.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    ClaudeCode,
    Codex,
    Antigravity,
    GeminiCli,
    #[serde(alias = "opencode")]
    OpenCode,
    Custom(String),
}

impl AgentKind {
    pub fn as_str(&self) -> &str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::GeminiCli => "gemini_cli",
            Self::OpenCode => "open_code",
            Self::Custom(name) => name.as_str(),
        }
    }

    pub fn from_str_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "claude_code" | "claude-code" | "claudecode" | "claude" => Self::ClaudeCode,
            "codex" | "openai_codex" | "openai-codex" => Self::Codex,
            "antigravity" | "agy" => Self::Antigravity,
            "gemini_cli" | "gemini-cli" | "gemini" => Self::GeminiCli,
            "open_code" | "open-code" | "opencode" => Self::OpenCode,
            other => Self::Custom(other.to_string()),
        }
    }
}

impl fmt::Display for AgentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Host desktop application or terminal environment hosting the agent session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostApp {
    Terminal,
    Orca,
    CodexDesktop,
    AntigravityApp,
    AntigravityIde,
    #[default]
    Unknown,
}

impl HostApp {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Orca => "orca",
            Self::CodexDesktop => "codex_desktop",
            Self::AntigravityApp => "antigravity_app",
            Self::AntigravityIde => "antigravity_ide",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_str_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "terminal" | "iterm2" | "iterm" | "warp" | "ghostty" | "wezterm" | "kitty"
            | "alacritty" => Self::Terminal,
            "orca" => Self::Orca,
            "codex_desktop" | "codex-desktop" => Self::CodexDesktop,
            "antigravity_app" | "antigravity-app" => Self::AntigravityApp,
            "antigravity_ide" | "antigravity-ide" => Self::AntigravityIde,
            _ => Self::Unknown,
        }
    }
}

impl fmt::Display for HostApp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Canonical normalized event kinds ingested from transcripts, hooks, HTTP API, or simulator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventType {
    SessionStart,
    PromptSubmit,
    PlanUpdate,
    ToolStart,
    ToolEnd,
    ToolFail,
    PermissionRequest,
    Notification,
    AssistantText,
    TurnStop,
    SubagentStop,
    SessionEnd,
}

impl EventType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SessionStart => "session_start",
            Self::PromptSubmit => "prompt_submit",
            Self::PlanUpdate => "plan_update",
            Self::ToolStart => "tool_start",
            Self::ToolEnd => "tool_end",
            Self::ToolFail => "tool_fail",
            Self::PermissionRequest => "permission_request",
            Self::Notification => "notification",
            Self::AssistantText => "assistant_text",
            Self::TurnStop => "turn_stop",
            Self::SubagentStop => "subagent_stop",
            Self::SessionEnd => "session_end",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "session_start" => Some(Self::SessionStart),
            "prompt_submit" | "user_prompt_submit" => Some(Self::PromptSubmit),
            "plan_update" => Some(Self::PlanUpdate),
            "tool_start" | "pre_tool_use" => Some(Self::ToolStart),
            "tool_end" | "post_tool_use" => Some(Self::ToolEnd),
            "tool_fail" | "post_tool_use_failure" => Some(Self::ToolFail),
            "permission_request" => Some(Self::PermissionRequest),
            "notification" => Some(Self::Notification),
            "assistant_text" => Some(Self::AssistantText),
            "turn_stop" | "stop" => Some(Self::TurnStop),
            "subagent_stop" => Some(Self::SubagentStop),
            "session_end" => Some(Self::SessionEnd),
            _ => None,
        }
    }
}

impl fmt::Display for EventType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Source channel through which an `AgentEvent` entered DeepDeep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IngestChannel {
    Transcript,
    Hook,
    HttpApi,
    Simulator,
}

impl IngestChannel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Transcript => "transcript",
            Self::Hook => "hook",
            Self::HttpApi => "http_api",
            Self::Simulator => "simulator",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "transcript" => Some(Self::Transcript),
            "hook" => Some(Self::Hook),
            "http_api" | "http" => Some(Self::HttpApi),
            "simulator" | "demo" => Some(Self::Simulator),
            _ => None,
        }
    }
}

impl fmt::Display for IngestChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Status of an explicit plan step item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanItemStatus {
    #[default]
    Pending,
    InProgress,
    Completed,
    Skipped,
    Failed,
}

impl PlanItemStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
        }
    }

    pub fn from_str_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "in_progress" | "in-progress" | "running" | "active" => Self::InProgress,
            "completed" | "done" | "finished" => Self::Completed,
            "skipped" | "cancelled" | "canceled" => Self::Skipped,
            "failed" | "error" => Self::Failed,
            _ => Self::Pending,
        }
    }
}

impl fmt::Display for PlanItemStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A single step inside an agent's explicit plan (`TodoWrite`, `update_steps`, `update_plan`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PlanItem {
    pub id: String,
    #[serde(alias = "title")]
    pub label: String,
    #[serde(default)]
    pub status: PlanItemStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<i64>,
    #[serde(default, alias = "duration_ms", skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_ms: Option<u64>,
    #[serde(default, alias = "is_added_mid_turn")]
    pub is_added_dynamically: bool,
}

/// Development lifecycle stage recognized by the two-layer adaptive stage FSM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageKind {
    #[default]
    Idle,
    Exploring,
    Planning,
    Coding,
    Verifying,
    Summarizing,
    Done,
    ExplicitStep,
}

impl StageKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Exploring => "exploring",
            Self::Planning => "planning",
            Self::Coding => "coding",
            Self::Verifying => "verifying",
            Self::Summarizing => "summarizing",
            Self::Done => "done",
            Self::ExplicitStep => "explicit_step",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "idle" => Some(Self::Idle),
            "exploring" => Some(Self::Exploring),
            "planning" => Some(Self::Planning),
            "coding" => Some(Self::Coding),
            "verifying" => Some(Self::Verifying),
            "summarizing" => Some(Self::Summarizing),
            "done" => Some(Self::Done),
            "explicit_step" | "explicit-step" => Some(Self::ExplicitStep),
            _ => None,
        }
    }

    pub fn is_active(&self) -> bool {
        !matches!(self, Self::Idle | Self::Done)
    }
}

impl fmt::Display for StageKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Orthogonal anomaly or attention overlay attached to an active stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnomalyKind {
    WaitingApproval,
    Retrying,
    Stalled,
}

impl AnomalyKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::WaitingApproval => "waiting_approval",
            Self::Retrying => "retrying",
            Self::Stalled => "stalled",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "waiting_approval" | "waiting-approval" => Some(Self::WaitingApproval),
            "retrying" => Some(Self::Retrying),
            "stalled" => Some(Self::Stalled),
            _ => None,
        }
    }
}

impl fmt::Display for AnomalyKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Coarse turn archetype used for hierarchical empirical Bayes ETA bucketing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskArchetype {
    Qa,
    Bugfix,
    Feature,
    Refactor,
    #[default]
    Unknown,
}

impl TaskArchetype {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Qa => "qa",
            Self::Bugfix => "bugfix",
            Self::Feature => "feature",
            Self::Refactor => "refactor",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_str_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "qa" | "question" | "research" => Self::Qa,
            "bugfix" | "bug_fix" | "fix" | "debug" => Self::Bugfix,
            "feature" | "feat" | "implement" => Self::Feature,
            "refactor" | "migration" | "cleanup" => Self::Refactor,
            _ => Self::Unknown,
        }
    }
}

impl fmt::Display for TaskArchetype {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Confidence tier for an ETA prediction interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfidenceLevel {
    High,
    Medium,
    #[default]
    Low,
}

impl ConfidenceLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }

    pub fn from_str_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "high" => Self::High,
            "medium" | "med" => Self::Medium,
            _ => Self::Low,
        }
    }
}

impl fmt::Display for ConfidenceLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Canonical unified event flowing through the DeepDeep event bus, state machine, and SQLite archive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AgentEvent {
    pub event_id: String,
    #[serde(default = "default_schema_version")]
    pub schema_version: u16,
    pub agent: AgentKind,
    #[serde(default)]
    pub host_app: HostApp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_pid: Option<u32>,
    pub event_type: EventType,
    pub timestamp_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_sig: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_items: Option<Vec<PlanItem>>,
    #[serde(default = "default_payload_json")]
    pub payload_json: Value,
    pub ingest_channel: IngestChannel,
}

impl AgentEvent {
    /// Scrubs common API keys and bearer tokens from `summary`, `plan_items` labels, and `payload_json`.
    pub fn redact_in_place(&mut self) {
        self.summary = redact_secrets(&self.summary);
        if let Some(items) = &mut self.plan_items {
            for item in items {
                item.label = redact_secrets(&item.label);
            }
        }
        self.payload_json = redact_json_value(&self.payload_json);
    }
}

struct RedactionRule {
    regex: Regex,
    replacement: &'static str,
}

fn secret_rules() -> &'static [RedactionRule] {
    static RULES: OnceLock<Vec<RedactionRule>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![
            // HTTP Authorization Bearer tokens (keep "Bearer " prefix for readability)
            RedactionRule {
                regex: Regex::new(r"(?i)\bBearer\s+[A-Za-z0-9\-._~+/=]{4,}").expect("valid regex"),
                replacement: "Bearer [REDACTED]",
            },
            // OpenAI / Anthropic / Stripe-style sk-... keys
            RedactionRule {
                regex: Regex::new(r"\bsk-[A-Za-z0-9_-]{12,}").expect("valid regex"),
                replacement: "[REDACTED]",
            },
            // GitHub classic & fine-grained PATs (ghp_, gho_, ghu_, ghs_, ghr_, github_pat_)
            RedactionRule {
                regex: Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9_]{12,}|github_pat_[A-Za-z0-9_]{12,})")
                    .expect("valid regex"),
                replacement: "[REDACTED]",
            },
            // Google API keys (AIza...)
            RedactionRule {
                regex: Regex::new(r"\bAIza[A-Za-z0-9_-]{16,}").expect("valid regex"),
                replacement: "[REDACTED]",
            },
            // Slack bot/user/app tokens (xoxb-, xoxp-, xoxa-, xoxr-, xoxs-)
            RedactionRule {
                regex: Regex::new(r"\bxox[baprs]-[A-Za-z0-9-]{10,}").expect("valid regex"),
                replacement: "[REDACTED]",
            },
            // AWS access key IDs
            RedactionRule {
                regex: Regex::new(r"\bAKIA[0-9A-Z]{16}\b").expect("valid regex"),
                replacement: "[REDACTED]",
            },
        ]
    })
}

/// Scrubs common secret/API token patterns (`sk-...`, `ghp_...`, `gho_...`, `AIza...`,
/// `Bearer ...`, `xoxb-...`, etc.) from arbitrary text before local storage or display.
pub fn redact_secrets(input: &str) -> String {
    let mut current = Cow::Borrowed(input);
    for rule in secret_rules() {
        if let Cow::Owned(replaced) = rule.regex.replace_all(current.as_ref(), rule.replacement) {
            current = Cow::Owned(replaced);
        }
    }
    current.into_owned()
}

/// Recursively scrubs string values within a JSON tree using [`redact_secrets`].
pub fn redact_json_value(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(redact_secrets(s)),
        Value::Array(items) => Value::Array(items.iter().map(redact_json_value).collect()),
        Value::Object(map) => {
            let mut redacted = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                redacted.insert(k.clone(), redact_json_value(v));
            }
            Value::Object(redacted)
        }
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn enum_snake_case_serde_roundtrip() {
        assert_eq!(
            serde_json::to_string(&AgentKind::ClaudeCode).unwrap(),
            "\"claude_code\""
        );
        assert_eq!(
            serde_json::to_string(&AgentKind::OpenCode).unwrap(),
            "\"open_code\""
        );
        assert_eq!(
            serde_json::from_str::<AgentKind>("\"opencode\"").unwrap(),
            AgentKind::OpenCode
        );
        assert_eq!(
            serde_json::to_string(&AgentKind::Custom("aider".to_string())).unwrap(),
            "{\"custom\":\"aider\"}"
        );
        assert_eq!(
            serde_json::to_string(&HostApp::CodexDesktop).unwrap(),
            "\"codex_desktop\""
        );
        assert_eq!(
            serde_json::to_string(&HostApp::AntigravityIde).unwrap(),
            "\"antigravity_ide\""
        );
        assert_eq!(
            serde_json::to_string(&EventType::PermissionRequest).unwrap(),
            "\"permission_request\""
        );
        assert_eq!(
            serde_json::to_string(&IngestChannel::HttpApi).unwrap(),
            "\"http_api\""
        );
        assert_eq!(
            serde_json::to_string(&PlanItemStatus::InProgress).unwrap(),
            "\"in_progress\""
        );
        assert_eq!(
            serde_json::to_string(&StageKind::ExplicitStep).unwrap(),
            "\"explicit_step\""
        );
        assert_eq!(
            serde_json::to_string(&AnomalyKind::WaitingApproval).unwrap(),
            "\"waiting_approval\""
        );
        assert_eq!(
            serde_json::to_string(&TaskArchetype::Bugfix).unwrap(),
            "\"bugfix\""
        );
        assert_eq!(
            serde_json::to_string(&ConfidenceLevel::Medium).unwrap(),
            "\"medium\""
        );
        assert!(now_utc_ms() > 0);
    }

    #[test]
    fn agent_event_roundtrip_and_redaction() {
        let mut event = AgentEvent {
            event_id: "evt_001".into(),
            schema_version: CURRENT_SCHEMA_VERSION,
            agent: AgentKind::ClaudeCode,
            host_app: HostApp::Orca,
            model: Some("claude-sonnet".into()),
            session_id: "sess_01".into(),
            parent_session_id: None,
            turn_id: Some("turn_1".into()),
            cwd: Some("/workspace/deepdeep".into()),
            repo_id: Some("repo_deepdeep".into()),
            branch: Some("feat/hud".into()),
            source_pid: Some(4242),
            event_type: EventType::ToolStart,
            timestamp_ms: 1_798_272_800_000,
            duration_ms: Some(1250),
            summary: format!("Export key {}-test-1234567890abcdef123456", "sk"),
            raw_tool: Some("Bash".into()),
            command_sig: Some("cargo test".into()),
            plan_items: Some(vec![PlanItem {
                id: "step_1".into(),
                label: format!("Verify token {}_{}", "ghp", "1234567890abcdef1234567890"),
                status: PlanItemStatus::InProgress,
                started_at_ms: Some(1_798_272_700_000),
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(30_000),
                is_added_dynamically: false,
            }]),
            payload_json: json!({
                "header": "Authorization: Bearer super_secret_token_98765",
                "nested": [
                    format!("{}{}", "AIzaSy", "DummyGoogleKey12345678901234"),
                    format!("{}-{}-{}", "xoxb", "1234567890", "abcdef12345")
                ]
            }),
            ingest_channel: IngestChannel::Hook,
        };

        let serialized = serde_json::to_string(&event).unwrap();
        assert!(serialized.contains("\"event_type\":\"tool_start\""));
        assert!(serialized.contains("\"ingest_channel\":\"hook\""));
        assert!(serialized.contains("\"label\":\"Verify token ghp_"));
        let deserialized: AgentEvent = serde_json::from_str(&serialized).unwrap();
        assert_eq!(deserialized, event);

        event.redact_in_place();
        assert!(!event.summary.contains("sk-test-"));
        assert!(event.summary.contains("[REDACTED]"));
        assert!(!event.plan_items.as_ref().unwrap()[0].label.contains("ghp_"));
        let payload_str = event.payload_json.to_string();
        assert!(!payload_str.contains("super_secret_token_98765"));
        assert!(!payload_str.contains("AIzaSyDummy"));
        assert!(!payload_str.contains("xoxb-1234567890"));
        assert!(payload_str.contains("Bearer [REDACTED]"));
    }

    #[test]
    fn redact_secrets_covers_all_patterns_without_false_positives() {
        let sk_tok = format!("{}-{}-{}", "sk", "proj", "abcdefghijkl1234567890");
        let ghp_tok = format!("{}_{}", "ghp", "abcdefghijklmnopqrstuvwxyz123456");
        let gho_tok = format!("{}_{}", "gho", "0123456789abcdef0123456789");
        let google_tok = format!("{}{}", "AIzaSy", "A1234567890abcdefGHIJKL");
        let slack_tok = format!(
            "{}-{}-{}-{}",
            "xoxb", "111222333444", "555666777888", "secretTokenValue"
        );
        let input = format!(
            "OPENAI_API_KEY={sk_tok} \
             GH={ghp_tok} \
             GHO={gho_tok} \
             GOOGLE={google_tok} \
             AUTH='Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig' \
             SLACK={slack_tok} \
             CMD='cargo test -p deepdeep-core -- task-runner disk-usage'"
        );
        let scrubbed = redact_secrets(&input);
        assert!(!scrubbed.contains("sk-proj-"));
        assert!(!scrubbed.contains("ghp_"));
        assert!(!scrubbed.contains("gho_"));
        assert!(!scrubbed.contains("AIzaSy"));
        assert!(!scrubbed.contains("eyJhbGci"));
        assert!(!scrubbed.contains("xoxb-"));
        assert!(scrubbed.contains("Bearer [REDACTED]"));
        // Normal command and hyphenated identifiers remain intact
        assert!(scrubbed.contains("cargo test -p deepdeep-core -- task-runner disk-usage"));
    }
}
