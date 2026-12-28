use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::event::{
    AgentKind, AnomalyKind, ConfidenceLevel, EventType, HostApp, IngestChannel, PlanItem,
    StageKind, TaskArchetype,
};
use crate::skin::SkinManifest;

/// Whether stage progress is driven by an explicit agent plan step or inferred implicit phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageMode {
    ExplicitStep,
    #[default]
    ImplicitPhase,
}

/// Lifecycle status of a tracked or archived session (DESIGN.md Section 6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    #[default]
    Running,
    Waiting,
    Stalled,
    Done,
    Archived,
}

impl SessionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Stalled => "stalled",
            Self::Done => "done",
            Self::Archived => "archived",
        }
    }

    pub fn from_str_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "waiting" => Self::Waiting,
            "stalled" => Self::Stalled,
            "done" | "completed" => Self::Done,
            "archived" => Self::Archived,
            _ => Self::Running,
        }
    }
}

/// Hierarchical empirical Bayes fallback bucket level (DESIGN.md Section 5.1 & 6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum BucketLevel {
    #[serde(alias = "l1")]
    L1,
    #[serde(alias = "l2")]
    L2,
    #[serde(alias = "l3")]
    L3,
    #[serde(alias = "l4")]
    L4,
    #[default]
    #[serde(alias = "l5")]
    L5,
}

impl BucketLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::L1 => "L1",
            Self::L2 => "L2",
            Self::L3 => "L3",
            Self::L4 => "L4",
            Self::L5 => "L5",
        }
    }
}

/// Mascot animation state covering the 8 core lifecycle states and 3 micro-interaction states
/// defined in DESIGN.md Section 8.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MascotState {
    #[default]
    IdleSleep,
    Exploring,
    Planning,
    Coding,
    Verifying,
    WaitingApproval,
    RetryingStalled,
    Celebrating,
    Poked,
    Dragging,
    EdgePeek,
}

impl MascotState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::IdleSleep => "idle_sleep",
            Self::Exploring => "exploring",
            Self::Planning => "planning",
            Self::Coding => "coding",
            Self::Verifying => "verifying",
            Self::WaitingApproval => "waiting_approval",
            Self::RetryingStalled => "retrying_stalled",
            Self::Celebrating => "celebrating",
            Self::Poked => "poked",
            Self::Dragging => "dragging",
            Self::EdgePeek => "edge_peek",
        }
    }

    /// Maps the current lifecycle stage and orthogonal anomaly into the canonical mascot state.
    pub fn from_stage_and_anomaly(stage: StageKind, anomaly: Option<AnomalyKind>) -> Self {
        match anomaly {
            Some(AnomalyKind::WaitingApproval) => Self::WaitingApproval,
            Some(AnomalyKind::Retrying | AnomalyKind::Stalled) => Self::RetryingStalled,
            None => match stage {
                StageKind::Idle => Self::IdleSleep,
                StageKind::Exploring => Self::Exploring,
                StageKind::Planning => Self::Planning,
                StageKind::Coding | StageKind::ExplicitStep | StageKind::Summarizing => {
                    Self::Coding
                }
                StageKind::Verifying => Self::Verifying,
                StageKind::Done => Self::Celebrating,
            },
        }
    }
}

/// Visual layout mode of the floating HUD window (DESIGN.md Section 9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HudMode {
    #[default]
    Compact,
    Queue,
    Detail,
    EdgePeek,
}

/// Key notification/alert category emitted via `hud:alert` (DESIGN.md Section 9.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    Done,
    WaitingApproval,
    Stalled,
    Retrying,
}

/// Built-in zero-side-effect simulator scenarios (DESIGN.md Section 9.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DemoScenario {
    #[default]
    SingleSmooth,
    OrcaParallel,
    ApprovalPreempt,
    RetryOverrun,
    StalledRecovery,
}

impl DemoScenario {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SingleSmooth => "single_smooth",
            Self::OrcaParallel => "orca_parallel",
            Self::ApprovalPreempt => "approval_preempt",
            Self::RetryOverrun => "retry_overrun",
            Self::StalledRecovery => "stalled_recovery",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "single_smooth" | "single" | "smooth" => Some(Self::SingleSmooth),
            "orca_parallel" | "orca" | "parallel" => Some(Self::OrcaParallel),
            "approval_preempt" | "approval" => Some(Self::ApprovalPreempt),
            "retry_overrun" | "retry" | "overrun" => Some(Self::RetryOverrun),
            "stalled_recovery" | "stalled" => Some(Self::StalledRecovery),
            _ => None,
        }
    }
}

/// Primary stage / explicit step progress view (DESIGN.md Section 4.4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct StageProgressView {
    pub mode: StageMode,
    pub stage_kind: StageKind,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_steps: Option<u32>,
    pub elapsed_ms: u64,
    pub progress_pct: f64,
    pub eta_p50_ms: u64,
    pub eta_p80_ms: u64,
    pub eta_low_ms: u64,
    pub eta_high_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_p50_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_p80_ms: Option<u64>,
    pub is_overrun: bool,
    #[serde(default)]
    pub overrun_ms: u64,
}

/// Secondary full-turn aggregate progress view (DESIGN.md Section 4.4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TurnProgressView {
    pub completed_units: u32,
    pub estimated_total_units: u32,
    pub elapsed_ms: u64,
    pub progress_pct: f64,
    pub eta_p50_ms: u64,
    pub eta_p80_ms: u64,
    pub eta_low_ms: u64,
    pub eta_high_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pace_factor: Option<f64>,
}

/// Comparable past session displayed inside the DetailPopover breakdown (DESIGN.md Section 7.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SimilarSessionRef {
    pub session_id: String,
    pub title: String,
    pub duration_ms: u64,
    pub ended_at_ms: i64,
    pub outcome: String,
}

/// Unified per-session progress snapshot pushed to the HUD (DESIGN.md Sections 4.4 & 7.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SessionProgressView {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    pub agent: AgentKind,
    pub host_app: HostApp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub title: String,
    pub status: SessionStatus,
    pub archetype: TaskArchetype,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anomaly: Option<AnomalyKind>,
    pub retry_round: u32,
    pub mascot_state: MascotState,
    pub priority_score: i32,
    pub is_pinned: bool,
    #[serde(default)]
    pub is_demo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_command: Option<String>,
    pub stage_progress: StageProgressView,
    pub turn_progress: TurnProgressView,
    #[serde(default)]
    pub plan_items: Vec<PlanItem>,
    pub confidence: ConfidenceLevel,
    pub bucket_level: BucketLevel,
    pub sample_count: u32,
    pub reason_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_diagnostic: Option<String>,
    #[serde(default)]
    pub similar_sessions: Vec<SimilarSessionRef>,
    pub started_at_ms: i64,
    pub last_event_at_ms: i64,
    #[serde(default)]
    pub subagent_count: u32,
}

/// Top-level HUD snapshot returned by `get_hud_snapshot` and pushed via `hud:state_updated`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HudSnapshot {
    pub timestamp_ms: i64,
    pub focus_session_id: Option<String>,
    pub pinned_session_id: Option<String>,
    pub mascot_state: MascotState,
    #[serde(default)]
    pub sessions: Vec<SessionProgressView>,
    pub active_count: u32,
    pub demo_mode: bool,
    pub demo_scenario: Option<DemoScenario>,
    pub dnd_enabled: bool,
    pub muted: bool,
    pub active_skin_id: String,
    pub hud_mode: HudMode,
}

/// Alert payload pushed via `hud:alert` (DESIGN.md Section 9.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HudAlert {
    pub alert_id: String,
    pub session_id: String,
    pub kind: AlertKind,
    pub title: String,
    pub message: String,
    pub sound: Option<String>,
    pub timestamp_ms: i64,
}

/// Cold-start historical backfill progress pushed via `backfill:progress`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BackfillProgress {
    pub scanned_files: u64,
    pub total_files: u64,
    pub imported_sessions: u64,
    pub in_progress: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_agent: Option<AgentKind>,
}

/// Skin change event payload pushed via `skin:changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SkinChangedEvent {
    pub skin_id: String,
    pub manifest: SkinManifest,
}

/// Filter parameters for dashboard analytics queries (`get_analytics`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AnalyticsFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Number of trailing days to include (`7`, `30`, `90`), or `None` for all history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
}

/// Stage time distribution item for the analytics dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct StageBreakdownItem {
    pub stage_kind: StageKind,
    pub avg_duration_ms: u64,
    pub p50_duration_ms: u64,
    pub p80_duration_ms: u64,
    pub share_pct: f64,
    pub sample_count: u64,
}

/// Slowest command ranking entry derived from `command_stats`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CommandLeaderboardItem {
    pub repo_id: String,
    pub command_sig: String,
    pub sample_count: u64,
    pub success_rate: f64,
    pub fail_rate: f64,
    pub p50_ms: u64,
    pub p80_ms: u64,
}

/// Single time-series point on the prediction accuracy chart (MAE + P80 coverage).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AccuracyPoint {
    pub date: String,
    pub mae_ms: u64,
    pub p80_coverage: f64,
    pub snapshot_count: u64,
}

/// Aggregated analytics report returned by `get_analytics`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AnalyticsReport {
    pub total_sessions: u64,
    pub total_turns: u64,
    pub overall_mae_ms: u64,
    pub overall_p80_coverage: f64,
    pub avg_turn_duration_ms: u64,
    #[serde(default)]
    pub stage_breakdown: Vec<StageBreakdownItem>,
    #[serde(default)]
    pub slowest_commands: Vec<CommandLeaderboardItem>,
    #[serde(default)]
    pub accuracy_trend: Vec<AccuracyPoint>,
    #[serde(default)]
    pub available_repos: Vec<String>,
    #[serde(default)]
    pub available_agents: Vec<AgentKind>,
    #[serde(default)]
    pub available_models: Vec<String>,
    pub db_size_bytes: u64,
}

fn default_page() -> u32 {
    1
}

fn default_page_size() -> u32 {
    20
}

/// Paginated history query parameters (`list_history_sessions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HistoryQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<SessionStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
    #[serde(default = "default_page")]
    pub page: u32,
    #[serde(default = "default_page_size")]
    pub page_size: u32,
}

impl Default for HistoryQuery {
    fn default() -> Self {
        Self {
            repo_id: None,
            agent: None,
            model: None,
            search: None,
            status: None,
            days: None,
            page: default_page(),
            page_size: default_page_size(),
        }
    }
}

/// Compact summary row for an archived or active session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SessionSummary {
    pub session_id: String,
    pub agent: AgentKind,
    pub host_app: HostApp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub title: String,
    pub status: SessionStatus,
    pub turn_count: u32,
    pub retry_rounds: u32,
    pub duration_ms: u64,
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<i64>,
    #[serde(default)]
    pub is_backfilled: bool,
}

/// Paginated response returned by `list_history_sessions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PagedSessions {
    pub items: Vec<SessionSummary>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
}

/// Archived turn record included in [`SessionTrace`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TurnRecord {
    pub turn_id: String,
    pub session_id: String,
    pub turn_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_summary: Option<String>,
    pub archetype: TaskArchetype,
    pub complexity_factor: f64,
    pub plan_mode: String,
    #[serde(default)]
    pub plan_items: Vec<PlanItem>,
    pub retry_rounds: u32,
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

/// Archived stage span record included in [`SessionTrace`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct StageSpanRecord {
    pub span_id: i64,
    pub turn_id: String,
    pub session_id: String,
    pub stage_kind: StageKind,
    pub stage_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_index: Option<u32>,
    pub retry_round: u32,
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub tool_count: u32,
    pub fail_count: u32,
}

/// Archived event row included in [`SessionTrace`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct EventRecord {
    pub event_id: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub event_type: EventType,
    pub ingest_channel: IngestChannel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_sig: Option<String>,
    pub summary: String,
    pub payload_json: Value,
    pub timestamp_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// Persisted ETA prediction snapshot included in [`SessionTrace`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PredictionSnapshotRecord {
    pub snapshot_id: i64,
    pub session_id: String,
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_id: Option<i64>,
    pub scope: String,
    pub bucket_level: BucketLevel,
    pub confidence: ConfidenceLevel,
    pub elapsed_ms: u64,
    pub pred_p50_ms: u64,
    pub pred_p80_ms: u64,
    pub pred_low_ms: u64,
    pub pred_high_ms: u64,
    pub reason_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_remaining_ms: Option<u64>,
    pub created_at_ms: i64,
}

/// Full local archive trace for one session (`get_session_trace`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SessionTrace {
    pub session: SessionSummary,
    pub turns: Vec<TurnRecord>,
    pub stage_spans: Vec<StageSpanRecord>,
    pub events: Vec<EventRecord>,
    #[serde(default)]
    pub predictions: Vec<PredictionSnapshotRecord>,
}

/// Result summary returned by `retrain_baseline`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RetrainSummary {
    pub buckets_updated: u64,
    pub commands_updated: u64,
    pub sessions_processed: u64,
    pub duration_ms: u64,
}

/// Result returned by `focus_session_window`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FocusResult {
    pub focused: bool,
    pub strategy: String,
    #[serde(default)]
    pub needs_permission: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_hint: Option<String>,
    pub message: String,
}

/// Target ecosystem supported by one-click hook installation/uninstallation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookTarget {
    ClaudeCode,
    Antigravity,
    Codex,
}

/// Result returned by `install_hooks` / `uninstall_hooks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HookInstallResult {
    pub target: HookTarget,
    pub installed: bool,
    pub config_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<String>,
    pub message: String,
}

/// Result returned by `export_archive` / `import_archive`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ArchiveOpResult {
    pub ok: bool,
    pub path: String,
    pub bytes: u64,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mascot_state_mapping_matches_design_spec() {
        assert_eq!(
            MascotState::from_stage_and_anomaly(
                StageKind::Coding,
                Some(AnomalyKind::WaitingApproval)
            ),
            MascotState::WaitingApproval
        );
        assert_eq!(
            MascotState::from_stage_and_anomaly(StageKind::Verifying, Some(AnomalyKind::Retrying)),
            MascotState::RetryingStalled
        );
        assert_eq!(
            MascotState::from_stage_and_anomaly(StageKind::Exploring, Some(AnomalyKind::Stalled)),
            MascotState::RetryingStalled
        );
        assert_eq!(
            MascotState::from_stage_and_anomaly(StageKind::Done, None),
            MascotState::Celebrating
        );
        assert_eq!(
            MascotState::from_stage_and_anomaly(StageKind::Idle, None),
            MascotState::IdleSleep
        );
    }

    #[test]
    fn ipc_types_serialize_in_snake_case() {
        let scenario = serde_json::to_string(&DemoScenario::OrcaParallel).unwrap();
        assert_eq!(scenario, "\"orca_parallel\"");

        let alert = HudAlert {
            alert_id: "a1".into(),
            session_id: "s1".into(),
            kind: AlertKind::WaitingApproval,
            title: "Approval needed".into(),
            message: "Waiting for user permission".into(),
            sound: Some("waiting_approval".into()),
            timestamp_ms: 1_700_000_000_000,
        };
        let json = serde_json::to_string(&alert).unwrap();
        assert!(json.contains("\"kind\":\"waiting_approval\""));
        let decoded: HudAlert = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, alert);

        assert_eq!(serde_json::to_string(&BucketLevel::L1).unwrap(), "\"L1\"");
        assert_eq!(
            serde_json::from_str::<BucketLevel>("\"l3\"").unwrap(),
            BucketLevel::L3
        );
    }

    #[test]
    fn hud_snapshot_roundtrip_snake_case() {
        let snapshot = HudSnapshot {
            timestamp_ms: 1_798_272_800_000,
            focus_session_id: Some("sess_1".into()),
            pinned_session_id: None,
            mascot_state: MascotState::Verifying,
            sessions: vec![SessionProgressView {
                session_id: "sess_1".into(),
                parent_session_id: None,
                agent: AgentKind::ClaudeCode,
                host_app: HostApp::Orca,
                model: Some("claude-sonnet".into()),
                repo_id: Some("bernardleex526/deepdeep".into()),
                repo_name: Some("deepdeep".into()),
                cwd: Some("/worktrees/feat-hud".into()),
                branch: Some("feat/hud".into()),
                title: "Implement HUD".into(),
                status: SessionStatus::Running,
                archetype: TaskArchetype::Feature,
                anomaly: None,
                retry_round: 0,
                mascot_state: MascotState::Verifying,
                priority_score: 50,
                is_pinned: false,
                is_demo: false,
                active_tool: Some("Bash".into()),
                active_command: Some("cargo test".into()),
                stage_progress: StageProgressView {
                    mode: StageMode::ExplicitStep,
                    stage_kind: StageKind::Verifying,
                    label: "3/4 运行测试".into(),
                    step_index: Some(2),
                    total_steps: Some(4),
                    elapsed_ms: 12_000,
                    progress_pct: 42.5,
                    eta_p50_ms: 18_000,
                    eta_p80_ms: 30_000,
                    eta_low_ms: 12_000,
                    eta_high_ms: 35_000,
                    baseline_p50_ms: Some(30_000),
                    baseline_p80_ms: Some(45_000),
                    is_overrun: false,
                    overrun_ms: 0,
                },
                turn_progress: TurnProgressView {
                    completed_units: 2,
                    estimated_total_units: 4,
                    elapsed_ms: 65_000,
                    progress_pct: 58.0,
                    eta_p50_ms: 48_000,
                    eta_p80_ms: 75_000,
                    eta_low_ms: 35_000,
                    eta_high_ms: 90_000,
                    pace_factor: Some(0.92),
                },
                plan_items: vec![],
                confidence: ConfidenceLevel::High,
                bucket_level: BucketLevel::L1,
                sample_count: 24,
                reason_text: "正在运行 cargo test".into(),
                llm_diagnostic: None,
                similar_sessions: vec![],
                started_at_ms: 1_798_272_735_000,
                last_event_at_ms: 1_798_272_800_000,
                subagent_count: 0,
            }],
            active_count: 1,
            demo_mode: false,
            demo_scenario: None,
            dnd_enabled: false,
            muted: false,
            active_skin_id: "default-whale".into(),
            hud_mode: HudMode::Compact,
        };

        let json = serde_json::to_string(&snapshot).unwrap();
        assert!(json.contains("\"stage_progress\""));
        assert!(json.contains("\"turn_progress\""));
        assert!(json.contains("\"mode\":\"explicit_step\""));
        let decoded: HudSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, snapshot);
    }
}
