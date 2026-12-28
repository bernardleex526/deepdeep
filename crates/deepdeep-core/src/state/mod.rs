//! Two-layer adaptive stage state machine (explicit plan tracker + implicit phase classifier
//! with hysteresis), orthogonal anomaly detector (`WaitingApproval`, `Retrying`, `Stalled`),
//! dual-channel Hook/Transcript deduplication, and decoupled persistence drain queues
//! (DESIGN.md Sections 3.4, 4, 5.6, 7.3).

pub mod anomaly;
pub mod plan_tracker;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::event::{
    AgentEvent, AgentKind, AnomalyKind, ConfidenceLevel, EventType, HostApp, IngestChannel,
    PlanItem, StageKind, TaskArchetype,
};
use crate::predictor::cmd_norm::{classify_command_stage, normalize_command};
use crate::predictor::{EtaEstimate, EtaPredictor, PredictionContext, StageObservation};
use crate::scheduler::compute_priority_score;
use crate::types::{
    AlertKind, BucketLevel, HudAlert, MascotState, PredictionSnapshotRecord, SessionProgressView,
    SessionStatus, StageMode, StageProgressView, StageSpanRecord, TurnProgressView, TurnRecord,
};

pub use anomaly::{
    compute_stall_threshold_ms, is_approval_trigger, AnomalyTracker, AnomalyTransitions,
    COMMAND_P80_STALL_MULTIPLIER, DEFAULT_STALL_THRESHOLD_MS, PLANNING_STALL_THRESHOLD_MS,
};
pub use plan_tracker::{
    implicit_stage_label, infer_stage_from_step_label, is_explicit_plan_event,
    is_incremental_plan_tool, ImplicitPhaseClassifier, PhaseTransition, PlanTracker,
    PlanUpdateDelta,
};

/// Cross-channel Hook/Transcript deduplication time window (`±3s`, DESIGN.md Section 3.4).
pub const DEDUP_WINDOW_MS: i64 = 3_000;

/// Celebration decay duration after `TurnStop` before transitioning `Done -> Idle` (15s).
pub const CELEBRATION_DECAY_MS: i64 = 15_000;

/// Default per-session, per-kind alert cooldown duration (60s, DESIGN.md Section 7.3).
pub const DEFAULT_ALERT_COOLDOWN_MS: i64 = 60_000;

/// Minimum interval between periodic prediction snapshots during a long-running stage (15s).
const SNAPSHOT_INTERVAL_MS: i64 = 15_000;

/// Maximum retained exact `event_id`s per session for idempotent deduplication.
const MAX_SEEN_EVENT_IDS: usize = 512;

/// Completed stage span paired with its session/turn context for Wave 3 SQLite persistence
/// and L1-L4 predictor training.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CompletedSpanObservation {
    pub span: StageSpanRecord,
    pub repo_id: Option<String>,
    pub agent: AgentKind,
    pub model: Option<String>,
    pub archetype: TaskArchetype,
}

impl CompletedSpanObservation {
    /// Converts this record into a [`StageObservation`] suitable for [`EtaPredictor`].
    pub fn to_stage_observation(&self) -> Option<StageObservation> {
        StageObservation::from_span(
            &self.span,
            self.repo_id.clone(),
            self.agent.clone(),
            self.model.clone(),
            self.archetype,
        )
    }
}

/// Completed shell command execution emitted for Wave 3 `command_stats` persistence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CompletedCommandRun {
    pub session_id: String,
    pub repo_id: Option<String>,
    pub command_sig: String,
    pub duration_ms: u64,
    pub succeeded: bool,
    pub completed_at_ms: i64,
}

/// Aggregated batch of completed records ready to persist to SQLite without coupling `state`
/// to `rusqlite`.
#[derive(Debug, Clone, Default)]
pub struct PersistenceBatch {
    pub completed_spans: Vec<StageSpanRecord>,
    pub enriched_spans: Vec<CompletedSpanObservation>,
    pub completed_turns: Vec<TurnRecord>,
    pub prediction_snapshots: Vec<PredictionSnapshotRecord>,
    pub command_runs: Vec<CompletedCommandRun>,
}

impl PersistenceBatch {
    pub fn is_empty(&self) -> bool {
        self.completed_spans.is_empty()
            && self.enriched_spans.is_empty()
            && self.completed_turns.is_empty()
            && self.prediction_snapshots.is_empty()
            && self.command_runs.is_empty()
    }
}

#[derive(Debug, Clone)]
struct RecentEventRecord {
    event_type: EventType,
    ingest_channel: IngestChannel,
    timestamp_ms: i64,
    raw_tool: Option<String>,
    command_sig: Option<String>,
    turn_id: Option<String>,
}

#[derive(Debug, Clone)]
struct ActiveStageSpan {
    span_id: i64,
    turn_id: String,
    stage_kind: StageKind,
    stage_label: String,
    step_index: Option<u32>,
    retry_round: u32,
    started_at_ms: i64,
    tool_count: u32,
    fail_count: u32,
    last_snapshot_at_ms: i64,
    overrun_snapshot_taken: bool,
}

#[derive(Debug, Clone)]
struct ActiveCommand {
    command_sig: String,
    started_at_ms: i64,
}

#[derive(Debug, Clone)]
struct ActiveTurn {
    turn_id: String,
    turn_index: u32,
    prompt_summary: Option<String>,
    archetype: TaskArchetype,
    complexity_factor: f64,
    started_at_ms: i64,
    max_retry_rounds: u32,
    initial_tools: Vec<String>,
    initial_commands: Vec<String>,
    last_turn_snapshot_at_ms: i64,
}

#[derive(Debug, Clone)]
struct SessionTracker {
    session_id: String,
    parent_session_id: Option<String>,
    agent: AgentKind,
    host_app: HostApp,
    model: Option<String>,
    repo_id: Option<String>,
    repo_name: Option<String>,
    cwd: Option<String>,
    branch: Option<String>,
    source_pid: Option<u32>,
    title: String,
    is_demo: bool,

    started_at_ms: i64,
    last_event_at_ms: i64,
    celebration_until_ms: Option<i64>,

    plan_tracker: PlanTracker,
    phase_classifier: ImplicitPhaseClassifier,
    anomaly_tracker: AnomalyTracker,

    turn_counter: u32,
    active_turn: Option<ActiveTurn>,
    active_span: Option<ActiveStageSpan>,
    active_tool: Option<String>,
    active_command: Option<ActiveCommand>,
    llm_diagnostic: Option<String>,
    active_subagents: HashSet<String>,

    // Deduplication state
    seen_event_id_set: HashSet<Arc<str>>,
    seen_event_id_order: VecDeque<Arc<str>>,
    recent_events: VecDeque<RecentEventRecord>,

    // Unfinalized prediction snapshots awaiting `actual_remaining_ms` backfill
    open_stage_snapshots: Vec<PredictionSnapshotRecord>,
    open_turn_snapshots: Vec<PredictionSnapshotRecord>,

    // Most recent rendered progress view
    view: SessionProgressView,
}

impl SessionTracker {
    fn new(event: &AgentEvent) -> Self {
        let repo_name = derive_repo_name(event.repo_id.as_deref(), event.cwd.as_deref());
        let title = derive_initial_title(event, repo_name.as_deref());
        let is_demo = event.ingest_channel == IngestChannel::Simulator;
        let view = default_progress_view(event, repo_name.clone(), title.clone(), is_demo);

        Self {
            session_id: event.session_id.clone(),
            parent_session_id: event.parent_session_id.clone(),
            agent: event.agent.clone(),
            host_app: event.host_app,
            model: event.model.clone(),
            repo_id: event.repo_id.clone(),
            repo_name,
            cwd: event.cwd.clone(),
            branch: event.branch.clone(),
            source_pid: event.source_pid,
            title,
            is_demo,
            started_at_ms: event.timestamp_ms,
            last_event_at_ms: event.timestamp_ms,
            celebration_until_ms: None,
            plan_tracker: PlanTracker::new(),
            phase_classifier: ImplicitPhaseClassifier::new(),
            anomaly_tracker: AnomalyTracker::new(),
            turn_counter: 0,
            active_turn: None,
            active_span: None,
            active_tool: None,
            active_command: None,
            llm_diagnostic: None,
            active_subagents: HashSet::new(),
            seen_event_id_set: HashSet::new(),
            seen_event_id_order: VecDeque::new(),
            recent_events: VecDeque::new(),
            open_stage_snapshots: Vec::new(),
            open_turn_snapshots: Vec::new(),
            view,
        }
    }

    fn record_seen_event_id(&mut self, event_id: &str) -> bool {
        if event_id.is_empty() {
            return true;
        }
        if self.seen_event_id_set.contains(event_id) {
            return false;
        }
        if self.seen_event_id_order.len() >= MAX_SEEN_EVENT_IDS {
            if let Some(oldest) = self.seen_event_id_order.pop_front() {
                self.seen_event_id_set.remove(&oldest);
            }
        }
        let id: Arc<str> = Arc::from(event_id);
        self.seen_event_id_set.insert(Arc::clone(&id));
        self.seen_event_id_order.push_back(id);
        true
    }

    fn is_cross_channel_duplicate(&self, event: &AgentEvent, norm_cmd: Option<&str>) -> bool {
        if event.ingest_channel == IngestChannel::Simulator {
            return false;
        }
        self.recent_events.iter().any(|prev| {
            if prev.ingest_channel == event.ingest_channel
                || prev.ingest_channel == IngestChannel::Simulator
            {
                return false;
            }
            if prev.event_type != event.event_type {
                return false;
            }
            if (event.timestamp_ms - prev.timestamp_ms).abs() > DEDUP_WINDOW_MS {
                return false;
            }
            match event.event_type {
                EventType::ToolStart | EventType::ToolEnd | EventType::ToolFail => {
                    match (prev.command_sig.as_deref(), norm_cmd) {
                        (Some(a), Some(b)) => a == b,
                        _ => match (&prev.raw_tool, &event.raw_tool) {
                            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                            _ => false,
                        },
                    }
                }
                EventType::PromptSubmit
                | EventType::PlanUpdate
                | EventType::TurnStop
                | EventType::SessionStart
                | EventType::SessionEnd
                | EventType::PermissionRequest => match (&prev.turn_id, &event.turn_id) {
                    (Some(a), Some(b)) => a == b,
                    _ => true,
                },
                EventType::AssistantText | EventType::Notification | EventType::SubagentStop => {
                    match (&prev.turn_id, &event.turn_id) {
                        (Some(a), Some(b)) => a == b,
                        _ => false,
                    }
                }
            }
        })
    }

    fn record_recent_event(&mut self, event: &AgentEvent, norm_cmd: Option<String>) {
        // Prune events older than 15s relative to incoming timestamp
        let cutoff = event.timestamp_ms.saturating_sub(15_000);
        while let Some(front) = self.recent_events.front() {
            if front.timestamp_ms < cutoff {
                self.recent_events.pop_front();
            } else {
                break;
            }
        }
        self.recent_events.push_back(RecentEventRecord {
            event_type: event.event_type,
            ingest_channel: event.ingest_channel,
            timestamp_ms: event.timestamp_ms,
            raw_tool: event.raw_tool.clone(),
            command_sig: norm_cmd,
            turn_id: event.turn_id.clone(),
        });
    }

    /// Enriches missing metadata fields without mutating state counts or stage transitions.
    fn enrich_metadata(&mut self, event: &AgentEvent) {
        if self.host_app == HostApp::Unknown && event.host_app != HostApp::Unknown {
            self.host_app = event.host_app;
        }
        if self.model.is_none() && event.model.is_some() {
            self.model = event.model.clone();
        }
        if self.cwd.is_none() && event.cwd.is_some() {
            self.cwd = event.cwd.clone();
        }
        if self.repo_id.is_none() && event.repo_id.is_some() {
            self.repo_id = event.repo_id.clone();
        }
        if self.repo_name.is_none() {
            self.repo_name = derive_repo_name(self.repo_id.as_deref(), self.cwd.as_deref());
        }
        if self.branch.is_none() && event.branch.is_some() {
            self.branch = event.branch.clone();
        }
        if self.source_pid.is_none() && event.source_pid.is_some() {
            self.source_pid = event.source_pid;
        }
        if !event.summary.trim().is_empty()
            && (event.event_type == EventType::PromptSubmit || self.title.is_empty())
        {
            self.title = truncate_title(&event.summary);
        }
        if let Some(turn) = &mut self.active_turn {
            if turn.prompt_summary.is_none()
                && event.event_type == EventType::PromptSubmit
                && !event.summary.trim().is_empty()
            {
                turn.prompt_summary = Some(event.summary.clone());
                if turn.archetype == TaskArchetype::Unknown {
                    turn.archetype = EtaPredictor::classify_archetype(
                        turn.prompt_summary.as_deref(),
                        &turn.initial_tools,
                        &turn.initial_commands,
                    );
                }
            }
            if let Some(ref incoming_turn_id) = event.turn_id {
                if turn.turn_id.starts_with("auto_turn_") {
                    turn.turn_id = incoming_turn_id.clone();
                }
            }
        }
    }

    fn effective_stage(&self) -> StageKind {
        let implicit = self.phase_classifier.current_stage();
        if matches!(implicit, StageKind::Idle | StageKind::Done) {
            return implicit;
        }
        if self.plan_tracker.is_active() {
            // If an explicit verifying command is actively running, preserve Verifying for mascot/ETA.
            if self
                .active_command
                .as_ref()
                .and_then(|c| classify_command_stage(&c.command_sig))
                == Some(StageKind::Verifying)
            {
                return StageKind::Verifying;
            }
            if let Some(step_stage) = self.plan_tracker.infer_active_step_stage() {
                if step_stage != StageKind::ExplicitStep {
                    return step_stage;
                }
            }
            return if implicit.is_active() {
                implicit
            } else {
                StageKind::ExplicitStep
            };
        }
        implicit
    }
}

/// Stateful engine tracking all live agent sessions, running the two-layer adaptive stage FSM,
/// orthogonal anomaly detection, live ETA prediction, alert cooldowns, and persistence queues.
#[derive(Debug)]
pub struct StateEngine {
    predictor: EtaPredictor,
    trackers: HashMap<String, SessionTracker>,
    session_order: Vec<String>,
    sessions: Vec<SessionProgressView>,
    alert_cooldown_ms: i64,
    last_alert_ms: HashMap<(String, AlertKind), i64>,
    next_span_id: i64,
    next_snapshot_id: i64,
    next_alert_seq: u64,
    pending_spans: Vec<StageSpanRecord>,
    pending_enriched_spans: Vec<CompletedSpanObservation>,
    pending_turns: Vec<TurnRecord>,
    pending_snapshots: Vec<PredictionSnapshotRecord>,
    pending_command_runs: Vec<CompletedCommandRun>,
}

impl Default for StateEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl StateEngine {
    /// Creates an empty [`StateEngine`] with a fresh Day-0 [`EtaPredictor`].
    pub fn new() -> Self {
        Self::with_predictor(EtaPredictor::new())
    }

    /// Creates a [`StateEngine`] backed by a pre-hydrated [`EtaPredictor`].
    pub fn with_predictor(predictor: EtaPredictor) -> Self {
        Self {
            predictor,
            trackers: HashMap::new(),
            session_order: Vec::new(),
            sessions: Vec::new(),
            alert_cooldown_ms: DEFAULT_ALERT_COOLDOWN_MS,
            last_alert_ms: HashMap::new(),
            next_span_id: 1,
            next_snapshot_id: 1,
            next_alert_seq: 1,
            pending_spans: Vec::new(),
            pending_enriched_spans: Vec::new(),
            pending_turns: Vec::new(),
            pending_snapshots: Vec::new(),
            pending_command_runs: Vec::new(),
        }
    }

    /// Immutable reference to the internal [`EtaPredictor`].
    pub fn predictor(&self) -> &EtaPredictor {
        &self.predictor
    }

    /// Mutable reference to the internal [`EtaPredictor`] (e.g. for hydration or retraining).
    pub fn predictor_mut(&mut self) -> &mut EtaPredictor {
        &mut self.predictor
    }

    /// Configures per-session, per-alert-kind cooldown duration in milliseconds.
    pub fn set_alert_cooldown_ms(&mut self, cooldown_ms: i64) {
        self.alert_cooldown_ms = cooldown_ms.max(0);
    }

    /// Removes all simulator/demo sessions without touching real session trackers or baselines.
    pub fn clear_demo_sessions(&mut self) {
        let demo_ids: Vec<String> = self
            .trackers
            .iter()
            .filter(|(_, t)| t.is_demo)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &demo_ids {
            self.trackers.remove(id);
            self.last_alert_ms.retain(|(sid, _), _| sid != id);
        }
        self.session_order.retain(|id| self.trackers.contains_key(id));
        self.rebuild_cached_views();
    }

    /// Applies an optional async LLM opening-complexity result to a live session.
    pub fn apply_llm_complexity(
        &mut self,
        session_id: &str,
        archetype: Option<TaskArchetype>,
        complexity_factor: f64,
        now_ms: i64,
    ) {
        let clamped = if complexity_factor.is_finite() {
            complexity_factor.clamp(0.6, 2.2)
        } else {
            1.0
        };
        if let Some(tracker) = self.trackers.get_mut(session_id) {
            if let Some(turn) = &mut tracker.active_turn {
                if let Some(arch) = archetype {
                    if arch != TaskArchetype::Unknown {
                        turn.archetype = arch;
                    }
                }
                turn.complexity_factor = clamped;
            }
            let view = compute_session_view(tracker, &self.predictor, now_ms);
            tracker.view = view;
            self.rebuild_cached_views();
        }
    }

    /// Attaches an optional async LLM Chinese diagnostic message to a live session.
    pub fn apply_llm_diagnostic(&mut self, session_id: &str, diagnostic: String) {
        if let Some(tracker) = self.trackers.get_mut(session_id) {
            tracker.llm_diagnostic = Some(diagnostic.clone());
            tracker.view.llm_diagnostic = Some(diagnostic);
            self.rebuild_cached_views();
        }
    }

    /// Ingests one canonical [`AgentEvent`] (handling exact and ±3s dual-channel Hook/Transcript
    /// deduplication, subagent grouping, two-layer stage transitions, anomaly detection,
    /// live ETA updates, and alert emission) and returns any newly triggered [`HudAlert`]s.
    pub fn ingest(&mut self, event: AgentEvent) -> Vec<HudAlert> {
        // Group child subagents under their parent session when the parent is tracked (DESIGN.md 3.1).
        if let Some(ref parent_id) = event.parent_session_id {
            if self.trackers.contains_key(parent_id) {
                let eval_now = {
                    let parent = self.trackers.get_mut(parent_id).expect("parent exists");
                    if matches!(
                        event.event_type,
                        EventType::SubagentStop | EventType::SessionEnd
                    ) {
                        parent.active_subagents.remove(&event.session_id);
                    } else {
                        parent.active_subagents.insert(event.session_id.clone());
                    }
                    parent.last_event_at_ms = parent.last_event_at_ms.max(event.timestamp_ms);
                    // Subagent activity proves forward progress: clear Stalled on parent!
                    parent.anomaly_tracker.clear_stalled();
                    parent.last_event_at_ms
                };
                let refreshed = {
                    let parent = self.trackers.get(parent_id).expect("parent exists");
                    compute_session_view(parent, &self.predictor, eval_now)
                };
                if let Some(parent) = self.trackers.get_mut(parent_id) {
                    parent.view = refreshed;
                }
                self.rebuild_cached_views();
                return Vec::new();
            }
        }

        let norm_cmd = extract_normalized_command(&event);
        let session_id = event.session_id.clone();

        if !self.trackers.contains_key(&session_id) {
            self.trackers
                .insert(session_id.clone(), SessionTracker::new(&event));
            self.session_order.push(session_id.clone());
        }

        let is_duplicate = {
            let tracker = self.trackers.get_mut(&session_id).expect("session inserted");
            if !tracker.record_seen_event_id(&event.event_id) {
                true
            } else if tracker.is_cross_channel_duplicate(&event, norm_cmd.as_deref()) {
                // Enrich missing metadata from Transcript (or secondary channel) without double-counting.
                tracker.enrich_metadata(&event);
                if let Some(ref items) = event.plan_items {
                    if !tracker.plan_tracker.is_active() && !items.is_empty() {
                        let default_est = self.predictor.stage_baseline_p50_ms(
                            tracker.repo_id.as_deref(),
                            &tracker.agent,
                            tracker.model.as_deref(),
                            tracker
                                .active_turn
                                .as_ref()
                                .map(|t| t.archetype)
                                .unwrap_or(TaskArchetype::Unknown),
                            StageKind::ExplicitStep,
                            event.timestamp_ms,
                        );
                        if is_incremental_plan_tool(event.raw_tool.as_deref()) {
                            tracker.plan_tracker.apply_incremental_update(
                                items,
                                event.timestamp_ms,
                                default_est,
                            );
                        } else {
                            tracker
                                .plan_tracker
                                .apply_update(items, event.timestamp_ms, default_est);
                        }
                    }
                }
                // If Transcript brings a missing `duration_ms` on ToolEnd, learn command timing if not yet recorded.
                if matches!(event.event_type, EventType::ToolEnd | EventType::ToolFail)
                    && !tracker.is_demo
                {
                    if let (Some(dur), Some(cmd)) = (event.duration_ms, norm_cmd.as_deref()) {
                        if dur > 0 && tracker.active_command.is_some() {
                            let succeeded = event.event_type == EventType::ToolEnd;
                            let repo = tracker.repo_id.clone();
                            tracker.active_command = None;
                            self.record_command_completion(
                                &session_id,
                                repo.as_deref(),
                                cmd,
                                dur,
                                succeeded,
                                event.timestamp_ms,
                            );
                        }
                    }
                }
                let view = compute_session_view(
                    self.trackers.get(&session_id).expect("session exists"),
                    &self.predictor,
                    event.timestamp_ms,
                );
                self.trackers.get_mut(&session_id).expect("session exists").view = view;
                true
            } else {
                false
            }
        };

        if is_duplicate {
            self.rebuild_cached_views();
            return Vec::new();
        }

        let mut alerts = Vec::new();
        let now_ms = event.timestamp_ms;

        // Pre-compute baseline prior for explicit step creation before mutably borrowing tracker.
        let default_step_prior = {
            let t = self.trackers.get(&session_id).expect("session exists");
            self.predictor.stage_baseline_p50_ms(
                t.repo_id.as_deref(),
                &t.agent,
                t.model.as_deref(),
                t.active_turn
                    .as_ref()
                    .map(|turn| turn.archetype)
                    .unwrap_or(TaskArchetype::Unknown),
                StageKind::ExplicitStep,
                now_ms,
            )
        };

        // 1. Update session metadata & dedup history
        {
            let tracker = self.trackers.get_mut(&session_id).expect("session exists");
            tracker.record_recent_event(&event, norm_cmd.clone());
            tracker.enrich_metadata(&event);
            tracker.last_event_at_ms = tracker.last_event_at_ms.max(now_ms);
            if event.event_type != EventType::TurnStop && event.event_type != EventType::SessionEnd
            {
                tracker.celebration_until_ms = None;
            }
        }

        // 2. Start a new turn if needed (on PromptSubmit or first active event with no active turn)
        let should_start_turn = {
            let tracker = self.trackers.get(&session_id).expect("session exists");
            match event.event_type {
                EventType::PromptSubmit => true,
                EventType::SessionStart | EventType::TurnStop | EventType::SessionEnd => false,
                _ => tracker.active_turn.is_none(),
            }
        };

        if should_start_turn {
            // Close any previous unclosed turn first.
            self.finalize_turn(&session_id, now_ms, "completed");

            let tracker = self.trackers.get_mut(&session_id).expect("session exists");
            tracker.turn_counter = tracker.turn_counter.saturating_add(1);
            let turn_id = event
                .turn_id
                .clone()
                .unwrap_or_else(|| format!("auto_turn_{}_{}", tracker.session_id, tracker.turn_counter));
            let prompt_summary = if event.event_type == EventType::PromptSubmit
                && !event.summary.trim().is_empty()
            {
                Some(event.summary.clone())
            } else {
                None
            };
            let archetype = EtaPredictor::classify_archetype(prompt_summary.as_deref(), &[], &[]);
            tracker.plan_tracker.reset();
            tracker.phase_classifier.start_new_turn();
            tracker.anomaly_tracker.reset_for_new_turn();
            tracker.llm_diagnostic = None;
            tracker.active_turn = Some(ActiveTurn {
                turn_id,
                turn_index: tracker.turn_counter,
                prompt_summary,
                archetype,
                complexity_factor: 1.0,
                started_at_ms: now_ms,
                max_retry_rounds: 0,
                initial_tools: Vec::new(),
                initial_commands: Vec::new(),
                last_turn_snapshot_at_ms: 0,
            });
        }

        // 3. Track early tool/command signals for dynamic archetype refinement & active tool/command
        let mut completed_cmd: Option<(Option<String>, String, u64, bool)> = None;
        let mut command_just_started = false;
        let is_verifying_context;
        {
            let tracker = self.trackers.get_mut(&session_id).expect("session exists");
            if let Some(turn) = &mut tracker.active_turn {
                if let Some(ref tool) = event.raw_tool {
                    if turn.initial_tools.len() < 8 {
                        turn.initial_tools.push(tool.clone());
                    }
                }
                if let Some(ref cmd) = norm_cmd {
                    if turn.initial_commands.len() < 8 {
                        turn.initial_commands.push(cmd.clone());
                    }
                }
                if matches!(turn.archetype, TaskArchetype::Unknown | TaskArchetype::Qa) {
                    let refined = EtaPredictor::classify_archetype(
                        turn.prompt_summary.as_deref(),
                        &turn.initial_tools,
                        &turn.initial_commands,
                    );
                    if refined != TaskArchetype::Unknown {
                        turn.archetype = refined;
                    }
                }
            }

            // Detect verifying context from command signature or stage
            let cmd_stage = norm_cmd.as_deref().and_then(classify_command_stage).or_else(|| {
                tracker
                    .active_command
                    .as_ref()
                    .and_then(|c| classify_command_stage(&c.command_sig))
            });
            is_verifying_context = cmd_stage == Some(StageKind::Verifying)
                || tracker.effective_stage() == StageKind::Verifying;

            match event.event_type {
                EventType::ToolStart => {
                    tracker.active_tool = event.raw_tool.clone();
                    if let Some(cmd) = norm_cmd.clone() {
                        tracker.active_command = Some(ActiveCommand {
                            command_sig: cmd,
                            started_at_ms: now_ms,
                        });
                        command_just_started = true;
                    }
                }
                EventType::ToolEnd | EventType::ToolFail => {
                    let succeeded = event.event_type == EventType::ToolEnd;
                    if let Some(active_cmd) = tracker.active_command.take() {
                        let sig = norm_cmd.clone().unwrap_or(active_cmd.command_sig);
                        let dur = event.duration_ms.unwrap_or_else(|| {
                            now_ms.saturating_sub(active_cmd.started_at_ms).max(0) as u64
                        });
                        if dur > 0 {
                            completed_cmd = Some((tracker.repo_id.clone(), sig, dur, succeeded));
                        }
                    } else if let (Some(sig), Some(dur)) = (norm_cmd.clone(), event.duration_ms) {
                        if dur > 0 {
                            completed_cmd = Some((tracker.repo_id.clone(), sig, dur, succeeded));
                        }
                    }
                    if tracker
                        .active_tool
                        .as_deref()
                        .zip(event.raw_tool.as_deref())
                        .is_none_or(|(a, b)| a.eq_ignore_ascii_case(b))
                    {
                        tracker.active_tool = None;
                    }
                }
                EventType::TurnStop | EventType::SessionEnd => {
                    tracker.active_tool = None;
                    tracker.active_command = None;
                }
                _ => {}
            }
        }

        // Feed completed command to predictor + persistence queue (skipping demo sessions)
        if let Some((repo, sig, dur, succeeded)) = completed_cmd {
            let is_demo = self.trackers.get(&session_id).is_some_and(|t| t.is_demo);
            if !is_demo {
                self.record_command_completion(
                    &session_id,
                    repo.as_deref(),
                    &sig,
                    dur,
                    succeeded,
                    now_ms,
                );
            }
        }

        // 4. Layer 1 explicit plan updates (if present)
        let mut explicit_completed_spans: Vec<(usize, PlanItem)> = Vec::new();
        let mut plan_step_changed = false;
        let is_incremental_plan = is_incremental_plan_tool(event.raw_tool.as_deref());
        if let Some(ref incoming_plan) = event.plan_items {
            if !incoming_plan.is_empty() {
                let tracker = self.trackers.get_mut(&session_id).expect("session exists");
                let delta = if is_incremental_plan {
                    tracker.plan_tracker.apply_incremental_update(
                        incoming_plan,
                        now_ms,
                        default_step_prior,
                    )
                } else {
                    tracker
                        .plan_tracker
                        .apply_update(incoming_plan, now_ms, default_step_prior)
                };
                explicit_completed_spans = delta.newly_completed_steps;
                plan_step_changed = delta.active_step_changed;
            }
        }

        // 5. Layer 2 implicit phase classifier (with hysteresis)
        let prev_effective_stage;
        let new_effective_stage;
        let phase_transition;
        {
            let tracker = self.trackers.get_mut(&session_id).expect("session exists");
            prev_effective_stage = tracker.effective_stage();
            let last_verify_failed = tracker.anomaly_tracker.last_verify_failed();
            phase_transition = tracker.phase_classifier.observe(&event, last_verify_failed);
            new_effective_stage = tracker.effective_stage();
        }

        // 6. Orthogonal anomaly tracking (preserving underlying stage!)
        let anomaly_transitions = {
            let tracker = self.trackers.get_mut(&session_id).expect("session exists");
            let tr = tracker
                .anomaly_tracker
                .on_event(&event, new_effective_stage, is_verifying_context);
            if let Some(turn) = &mut tracker.active_turn {
                turn.max_retry_rounds = turn.max_retry_rounds.max(tracker.anomaly_tracker.retry_round());
            }
            tr
        };

        // 7. Update active stage span & record completed spans (exactly ONE canonical span per step)
        let mut stage_or_step_changed = false;

        if matches!(event.event_type, EventType::TurnStop | EventType::SessionEnd) {
            {
                let tracker = self.trackers.get_mut(&session_id).expect("session exists");
                tracker.plan_tracker.mark_all_completed(now_ms);
                tracker.celebration_until_ms = Some(now_ms.saturating_add(CELEBRATION_DECAY_MS));
            }
            self.finalize_turn(&session_id, now_ms, "completed");

            let title = self
                .trackers
                .get(&session_id)
                .map(|t| t.title.clone())
                .unwrap_or_else(|| session_id.clone());
            if let Some(alert) = self.maybe_emit_alert(
                &session_id,
                AlertKind::Done,
                format!("任务已完成 · {title}"),
                "深潜搞定收工，可以切回去验收啦~".to_string(),
                Some("done".to_string()),
                now_ms,
            ) {
                alerts.push(alert);
            }
        } else {
            let active_span_step_idx = self
                .trackers
                .get(&session_id)
                .and_then(|t| t.active_span.as_ref())
                .and_then(|s| s.step_index);

            // Rotate active span on stage/step transition or when the active step just completed.
            let active_step_completed = active_span_step_idx.is_some_and(|idx| {
                explicit_completed_spans
                    .iter()
                    .any(|(c_idx, _)| *c_idx as u32 == idx)
            });

            let need_span_rotation = {
                let tracker = self.trackers.get(&session_id).expect("session exists");
                if !new_effective_stage.is_active() {
                    false
                } else if tracker.active_span.is_none() {
                    true
                } else if tracker.plan_tracker.is_active() {
                    plan_step_changed || active_step_completed
                } else {
                    phase_transition.flipped || prev_effective_stage != new_effective_stage
                }
            };

            let closed_step_idx = if need_span_rotation {
                let closed = active_span_step_idx;
                self.close_active_span(&session_id, now_ms);
                self.open_active_span(&session_id, now_ms);
                stage_or_step_changed = true;
                closed
            } else {
                None
            };

            // Only emit fallback spans for batch-completed steps that were NOT already closed above.
            for (step_idx, completed_step) in explicit_completed_spans {
                if closed_step_idx != Some(step_idx as u32) {
                    self.record_explicit_step_span(&session_id, step_idx as u32, &completed_step);
                }
            }

            if let Some(tracker) = self.trackers.get_mut(&session_id) {
                let retry_round = tracker.anomaly_tracker.retry_round();
                if let Some(span) = tracker.active_span.as_mut() {
                    match event.event_type {
                        EventType::ToolStart => {
                            span.tool_count = span.tool_count.saturating_add(1);
                        }
                        EventType::ToolFail => {
                            span.fail_count = span.fail_count.saturating_add(1);
                        }
                        _ => {}
                    }
                    span.retry_round = retry_round;
                }
            }
        }

        // 8. Emit anomaly alerts (respecting per-session cooldown)
        if anomaly_transitions.entered_waiting_approval {
            let summary = if event.summary.trim().is_empty() {
                "Agent 正在等待你的审批授权".to_string()
            } else {
                event.summary.clone()
            };
            if let Some(alert) = self.maybe_emit_alert(
                &session_id,
                AlertKind::WaitingApproval,
                "等待审批授权".to_string(),
                summary,
                Some("waiting_approval".to_string()),
                now_ms,
            ) {
                alerts.push(alert);
            }
        }

        let current_retry_round = self
            .trackers
            .get(&session_id)
            .map(|t| t.anomaly_tracker.retry_round())
            .unwrap_or(0);
        if (anomaly_transitions.entered_retrying || anomaly_transitions.retry_round_incremented)
            && current_retry_round >= 2
        {
            if let Some(alert) = self.maybe_emit_alert(
                &session_id,
                AlertKind::Retrying,
                format!("连续失败重试（第 {current_retry_round} 轮）"),
                "检测到测试或命令连续失败，可能需要切回排查".to_string(),
                Some("retrying".to_string()),
                now_ms,
            ) {
                alerts.push(alert);
            }
        }

        // 9. Recompute live SessionProgressView & emit key prediction snapshots
        let view = {
            let tracker = self.trackers.get(&session_id).expect("session exists");
            compute_session_view(tracker, &self.predictor, now_ms)
        };
        let is_overrun = view.stage_progress.is_overrun;
        {
            let tracker = self.trackers.get_mut(&session_id).expect("session exists");
            tracker.view = view;
        }

        if stage_or_step_changed || command_just_started || is_overrun {
            self.maybe_capture_prediction_snapshots(
                &session_id,
                now_ms,
                stage_or_step_changed || command_just_started,
            );
        }

        self.rebuild_cached_views();
        alerts
    }

    /// Advances time-based detectors (dynamic stall thresholds, celebration 15s decay,
    /// live elapsed/ETA progression, and overrun recalibration snapshots) to `now_ms`.
    pub fn tick(&mut self, now_ms: i64) -> Vec<HudAlert> {
        let mut alerts = Vec::new();
        // Archived trackers keep their turn counters and dedup history for resumed sessions.
        if self.sessions.is_empty() {
            return alerts;
        }
        let ids: Vec<_> = self.sessions.iter().map(|s| s.session_id.clone()).collect();

        for session_id in ids {
            let mut entered_stalled = false;
            let mut stall_title = String::new();
            let mut stall_silence_secs = 0i64;
            let mut should_snapshot = false;

            // Look up running command P80 before mutably borrowing tracker.
            let running_cmd_p80 = self.trackers.get(&session_id).and_then(|t| {
                t.active_command.as_ref().and_then(|c| {
                    self.predictor
                        .command_p80_ms(t.repo_id.as_deref(), &c.command_sig, now_ms)
                })
            });

            if let Some(tracker) = self.trackers.get_mut(&session_id) {
                // 1. 15-second celebration decay: `Done -> Idle`
                if let Some(until_ms) = tracker.celebration_until_ms {
                    if now_ms >= until_ms {
                        tracker.celebration_until_ms = None;
                        tracker.phase_classifier.force_stage(StageKind::Idle);
                        tracker.plan_tracker.reset();
                        tracker.recent_events = VecDeque::new();
                        tracker.llm_diagnostic = None;
                    }
                }

                // 2. Dynamic stall detection
                let current_stage = tracker.effective_stage();
                if current_stage.is_active() {
                    let tr = tracker.anomaly_tracker.on_tick(
                        now_ms,
                        tracker.last_event_at_ms,
                        current_stage,
                        tracker.model.as_deref(),
                        running_cmd_p80,
                    );
                    if tr.entered_stalled {
                        entered_stalled = true;
                        stall_title = tracker.title.clone();
                        stall_silence_secs =
                            now_ms.saturating_sub(tracker.last_event_at_ms) / 1_000;
                    }
                }

                // 3. Recompute live progress view at `now_ms`
                let view = compute_session_view(tracker, &self.predictor, now_ms);
                let overrun_newly_triggered = view.stage_progress.is_overrun
                    && tracker
                        .active_span
                        .as_ref()
                        .is_some_and(|s| !s.overrun_snapshot_taken);
                let periodic_due = tracker.active_span.as_ref().is_some_and(|s| {
                    now_ms.saturating_sub(s.last_snapshot_at_ms) >= SNAPSHOT_INTERVAL_MS
                });
                should_snapshot =
                    current_stage.is_active() && (overrun_newly_triggered || periodic_due);
                tracker.view = view;
            }

            if entered_stalled {
                if let Some(alert) = self.maybe_emit_alert(
                    &session_id,
                    AlertKind::Stalled,
                    format!("疑似卡死 · {stall_title}"),
                    format!("已静默 {stall_silence_secs}s 无新进展，建议检查终端状态"),
                    Some("stalled".to_string()),
                    now_ms,
                ) {
                    alerts.push(alert);
                }
            }

            if should_snapshot {
                self.maybe_capture_prediction_snapshots(&session_id, now_ms, false);
            }
        }

        self.rebuild_cached_views();
        alerts
    }

    /// Returns active and recently completed sessions, excluding archived turns.
    pub fn active_sessions(&self) -> &[SessionProgressView] {
        &self.sessions
    }

    /// Returns mutable snapshots of all currently tracked sessions (e.g. for `FocusScheduler`).
    pub fn active_sessions_mut(&mut self) -> &mut [SessionProgressView] {
        &mut self.sessions
    }

    /// Looks up one tracked session's latest [`SessionProgressView`] by `session_id`.
    pub fn get_session(&self, session_id: &str) -> Option<&SessionProgressView> {
        self.trackers.get(session_id).map(|t| &t.view)
    }

    /// Drains completed [`StageSpanRecord`]s ready for SQLite archival.
    pub fn drain_completed_spans(&mut self) -> Vec<StageSpanRecord> {
        std::mem::take(&mut self.pending_spans)
    }

    /// Drains completed enriched [`CompletedSpanObservation`]s (carrying `repo_id`, `agent`,
    /// `model`, `archetype`) ready for SQLite archival and predictor training.
    pub fn drain_enriched_spans(&mut self) -> Vec<CompletedSpanObservation> {
        std::mem::take(&mut self.pending_enriched_spans)
    }

    /// Drains completed [`TurnRecord`]s ready for SQLite archival.
    pub fn drain_completed_turns(&mut self) -> Vec<TurnRecord> {
        std::mem::take(&mut self.pending_turns)
    }

    /// Drains finalized [`PredictionSnapshotRecord`]s (with `actual_remaining_ms` backfilled)
    /// ready for SQLite archival.
    pub fn drain_prediction_snapshots(&mut self) -> Vec<PredictionSnapshotRecord> {
        std::mem::take(&mut self.pending_snapshots)
    }

    /// Drains completed [`CompletedCommandRun`]s ready for SQLite `command_stats` updates.
    pub fn drain_command_runs(&mut self) -> Vec<CompletedCommandRun> {
        std::mem::take(&mut self.pending_command_runs)
    }

    /// Drains all pending persistence records in one call.
    pub fn drain_persistence_batch(&mut self) -> PersistenceBatch {
        PersistenceBatch {
            completed_spans: self.drain_completed_spans(),
            enriched_spans: self.drain_enriched_spans(),
            completed_turns: self.drain_completed_turns(),
            prediction_snapshots: self.drain_prediction_snapshots(),
            command_runs: self.drain_command_runs(),
        }
    }

    fn record_command_completion(
        &mut self,
        session_id: &str,
        repo_id: Option<&str>,
        command_sig: &str,
        duration_ms: u64,
        succeeded: bool,
        completed_at_ms: i64,
    ) {
        self.predictor.observe_command_execution(
            repo_id,
            command_sig,
            duration_ms,
            succeeded,
            completed_at_ms,
        );
        self.pending_command_runs.push(CompletedCommandRun {
            session_id: session_id.to_string(),
            repo_id: repo_id.map(str::to_string),
            command_sig: command_sig.to_string(),
            duration_ms,
            succeeded,
            completed_at_ms,
        });
    }

    fn open_active_span(&mut self, session_id: &str, now_ms: i64) {
        let span_id = self.next_span_id;
        self.next_span_id += 1;

        let Some(tracker) = self.trackers.get_mut(session_id) else {
            return;
        };
        let stage_kind = tracker.effective_stage();
        if !stage_kind.is_active() {
            return;
        }
        let turn_id = tracker
            .active_turn
            .as_ref()
            .map(|t| t.turn_id.clone())
            .unwrap_or_else(|| format!("auto_turn_{}", tracker.session_id));

        let (stage_label, step_index) = if tracker.plan_tracker.is_active() {
            (
                tracker
                    .plan_tracker
                    .active_step_label()
                    .unwrap_or_else(|| implicit_stage_label(stage_kind).to_string()),
                tracker.plan_tracker.active_step_index().map(|i| i as u32),
            )
        } else {
            (implicit_stage_label(stage_kind).to_string(), None)
        };

        tracker.active_span = Some(ActiveStageSpan {
            span_id,
            turn_id,
            stage_kind,
            stage_label,
            step_index,
            retry_round: tracker.anomaly_tracker.retry_round(),
            started_at_ms: now_ms,
            tool_count: 0,
            fail_count: 0,
            last_snapshot_at_ms: 0,
            overrun_snapshot_taken: false,
        });
    }

    fn close_active_span(&mut self, session_id: &str, ended_at_ms: i64) {
        let closed = {
            let Some(tracker) = self.trackers.get_mut(session_id) else {
                return;
            };
            let Some(active) = tracker.active_span.take() else {
                return;
            };
            let open_snaps = std::mem::take(&mut tracker.open_stage_snapshots);
            let duration_ms = ended_at_ms.saturating_sub(active.started_at_ms).max(0) as u64;
            let span = StageSpanRecord {
                span_id: active.span_id,
                turn_id: active.turn_id,
                session_id: tracker.session_id.clone(),
                stage_kind: active.stage_kind,
                stage_label: active.stage_label,
                step_index: active.step_index,
                retry_round: active.retry_round,
                started_at_ms: active.started_at_ms,
                ended_at_ms: Some(ended_at_ms),
                duration_ms: Some(duration_ms),
                tool_count: active.tool_count,
                fail_count: active.fail_count,
            };
            let obs = CompletedSpanObservation {
                span: span.clone(),
                repo_id: tracker.repo_id.clone(),
                agent: tracker.agent.clone(),
                model: tracker.model.clone(),
                archetype: tracker
                    .active_turn
                    .as_ref()
                    .map(|t| t.archetype)
                    .unwrap_or(TaskArchetype::Unknown),
            };
            (tracker.is_demo, span, obs, open_snaps)
        };

        let (is_demo, span, obs, mut open_snaps) = closed;
        if is_demo {
            return;
        }

        // Backfill `actual_remaining_ms` for every stage snapshot captured during this span.
        for snap in &mut open_snaps {
            snap.actual_remaining_ms =
                Some(ended_at_ms.saturating_sub(snap.created_at_ms).max(0) as u64);
        }
        self.pending_snapshots.extend(open_snaps);

        if span.duration_ms.unwrap_or(0) >= 500 && span.stage_kind.is_active() {
            if let Some(stage_obs) = obs.to_stage_observation() {
                self.predictor.observe_stage_sample(&stage_obs);
                // When this canonical span belongs to an explicit plan step with an inferred
                // semantic stage (e.g. Coding/Verifying), also train the ExplicitStep bucket
                // (including the final step on TurnStop) without duplicating the span record.
                if span.step_index.is_some() && stage_obs.stage_kind != StageKind::ExplicitStep {
                    let mut explicit_obs = stage_obs;
                    explicit_obs.stage_kind = StageKind::ExplicitStep;
                    self.predictor.observe_stage_sample(&explicit_obs);
                }
            }
            self.pending_spans.push(span);
            self.pending_enriched_spans.push(obs);
        }
    }

    fn record_explicit_step_span(&mut self, session_id: &str, step_idx: u32, step: &PlanItem) {
        let Some(duration_ms) = step.elapsed_ms.filter(|&d| d >= 500) else {
            return;
        };
        let span_id = self.next_span_id;
        self.next_span_id += 1;

        let extracted = {
            let Some(tracker) = self.trackers.get(session_id) else {
                return;
            };
            if tracker.is_demo {
                return;
            }
            let turn_id = tracker
                .active_turn
                .as_ref()
                .map(|t| t.turn_id.clone())
                .unwrap_or_else(|| format!("auto_turn_{}", tracker.session_id));
            let started = step
                .started_at_ms
                .unwrap_or_else(|| step.ended_at_ms.unwrap_or(tracker.last_event_at_ms) - duration_ms as i64);
            let ended = step.ended_at_ms.unwrap_or(started + duration_ms as i64);
            let span = StageSpanRecord {
                span_id,
                turn_id,
                session_id: tracker.session_id.clone(),
                stage_kind: StageKind::ExplicitStep,
                stage_label: step.label.clone(),
                step_index: Some(step_idx),
                retry_round: tracker.anomaly_tracker.retry_round(),
                started_at_ms: started,
                ended_at_ms: Some(ended),
                duration_ms: Some(duration_ms),
                tool_count: 0,
                fail_count: 0,
            };
            let obs = CompletedSpanObservation {
                span: span.clone(),
                repo_id: tracker.repo_id.clone(),
                agent: tracker.agent.clone(),
                model: tracker.model.clone(),
                archetype: tracker
                    .active_turn
                    .as_ref()
                    .map(|t| t.archetype)
                    .unwrap_or(TaskArchetype::Unknown),
            };
            (span, obs)
        };

        let (span, obs) = extracted;
        if let Some(stage_obs) = obs.to_stage_observation() {
            self.predictor.observe_stage_sample(&stage_obs);
        }
        self.pending_spans.push(span);
        self.pending_enriched_spans.push(obs);
    }

    fn finalize_turn(&mut self, session_id: &str, ended_at_ms: i64, outcome: &str) {
        self.close_active_span(session_id, ended_at_ms);

        let closed = {
            let Some(tracker) = self.trackers.get_mut(session_id) else {
                return;
            };
            let Some(turn) = tracker.active_turn.take() else {
                return;
            };
            let open_turn_snaps = std::mem::take(&mut tracker.open_turn_snapshots);
            let duration_ms = ended_at_ms.saturating_sub(turn.started_at_ms).max(0) as u64;
            let record = TurnRecord {
                turn_id: turn.turn_id,
                session_id: tracker.session_id.clone(),
                turn_index: turn.turn_index,
                prompt_summary: turn.prompt_summary,
                archetype: turn.archetype,
                complexity_factor: turn.complexity_factor,
                plan_mode: if tracker.plan_tracker.is_active() {
                    "explicit".to_string()
                } else {
                    "implicit".to_string()
                },
                plan_items: tracker.plan_tracker.items().to_vec(),
                retry_rounds: turn.max_retry_rounds,
                started_at_ms: turn.started_at_ms,
                ended_at_ms: Some(ended_at_ms),
                duration_ms: Some(duration_ms),
                outcome: Some(outcome.to_string()),
            };
            (tracker.is_demo, record, open_turn_snaps)
        };

        let (is_demo, record, mut open_turn_snaps) = closed;
        if is_demo {
            return;
        }

        for snap in &mut open_turn_snaps {
            snap.actual_remaining_ms =
                Some(ended_at_ms.saturating_sub(snap.created_at_ms).max(0) as u64);
        }
        self.pending_snapshots.extend(open_turn_snaps);
        self.pending_turns.push(record);
    }

    fn maybe_capture_prediction_snapshots(
        &mut self,
        session_id: &str,
        now_ms: i64,
        force: bool,
    ) {
        let Some(tracker) = self.trackers.get(session_id) else {
            return;
        };
        if tracker.is_demo {
            return;
        }
        let Some(turn) = tracker.active_turn.as_ref() else {
            return;
        };
        let Some(span) = tracker.active_span.as_ref() else {
            return;
        };

        let view = &tracker.view;
        let take_stage = force
            || (view.stage_progress.is_overrun && !span.overrun_snapshot_taken)
            || now_ms.saturating_sub(span.last_snapshot_at_ms) >= SNAPSHOT_INTERVAL_MS;
        let take_turn =
            force || now_ms.saturating_sub(turn.last_turn_snapshot_at_ms) >= SNAPSHOT_INTERVAL_MS;

        let stage_snap = if take_stage {
            let id = self.next_snapshot_id;
            self.next_snapshot_id += 1;
            Some(PredictionSnapshotRecord {
                snapshot_id: id,
                session_id: tracker.session_id.clone(),
                turn_id: turn.turn_id.clone(),
                span_id: Some(span.span_id),
                scope: "stage".to_string(),
                bucket_level: view.bucket_level,
                confidence: view.confidence,
                elapsed_ms: view.stage_progress.elapsed_ms,
                pred_p50_ms: view.stage_progress.eta_p50_ms,
                pred_p80_ms: view.stage_progress.eta_p80_ms,
                pred_low_ms: view.stage_progress.eta_low_ms,
                pred_high_ms: view.stage_progress.eta_high_ms,
                reason_text: view.reason_text.clone(),
                actual_remaining_ms: None,
                created_at_ms: now_ms,
            })
        } else {
            None
        };

        let turn_snap = if take_turn {
            let id = self.next_snapshot_id;
            self.next_snapshot_id += 1;
            Some(PredictionSnapshotRecord {
                snapshot_id: id,
                session_id: tracker.session_id.clone(),
                turn_id: turn.turn_id.clone(),
                span_id: None,
                scope: "turn".to_string(),
                bucket_level: view.bucket_level,
                confidence: view.confidence,
                elapsed_ms: view.turn_progress.elapsed_ms,
                pred_p50_ms: view.turn_progress.eta_p50_ms,
                pred_p80_ms: view.turn_progress.eta_p80_ms,
                pred_low_ms: view.turn_progress.eta_low_ms,
                pred_high_ms: view.turn_progress.eta_high_ms,
                reason_text: view.reason_text.clone(),
                actual_remaining_ms: None,
                created_at_ms: now_ms,
            })
        } else {
            None
        };

        if let Some(tracker) = self.trackers.get_mut(session_id) {
            if let Some(s) = stage_snap {
                if let Some(sp) = tracker.active_span.as_mut() {
                    sp.last_snapshot_at_ms = now_ms;
                    if tracker.view.stage_progress.is_overrun {
                        sp.overrun_snapshot_taken = true;
                    }
                }
                tracker.open_stage_snapshots.push(s);
            }
            if let Some(t) = turn_snap {
                if let Some(active_turn) = tracker.active_turn.as_mut() {
                    active_turn.last_turn_snapshot_at_ms = now_ms;
                }
                tracker.open_turn_snapshots.push(t);
            }
        }
    }

    fn maybe_emit_alert(
        &mut self,
        session_id: &str,
        kind: AlertKind,
        title: String,
        message: String,
        sound: Option<String>,
        now_ms: i64,
    ) -> Option<HudAlert> {
        let key = (session_id.to_string(), kind);
        if let Some(&last_ms) = self.last_alert_ms.get(&key) {
            if now_ms.saturating_sub(last_ms) < self.alert_cooldown_ms {
                return None;
            }
        }
        self.last_alert_ms.retain(|_, at| now_ms.saturating_sub(*at) < self.alert_cooldown_ms);
        self.last_alert_ms.insert(key, now_ms);
        let seq = self.next_alert_seq;
        self.next_alert_seq += 1;
        Some(HudAlert {
            alert_id: format!("alert_{seq}_{session_id}"),
            session_id: session_id.to_string(),
            kind,
            title,
            message,
            sound,
            timestamp_ms: now_ms,
        })
    }

    fn rebuild_cached_views(&mut self) {
        self.sessions.clear();
        for id in &self.session_order {
            if let Some(tracker) = self.trackers.get(id) {
                if tracker.view.status != SessionStatus::Archived {
                    self.sessions.push(tracker.view.clone());
                }
            }
        }
    }
}

fn compute_session_view(
    tracker: &SessionTracker,
    predictor: &EtaPredictor,
    now_ms: i64,
) -> SessionProgressView {
    let stage_kind = tracker.effective_stage();
    let anomaly = tracker.anomaly_tracker.active_anomaly();
    let retry_round = tracker.anomaly_tracker.retry_round();
    let archetype = tracker
        .active_turn
        .as_ref()
        .map(|t| t.archetype)
        .unwrap_or(TaskArchetype::Unknown);
    let complexity_factor = tracker
        .active_turn
        .as_ref()
        .map(|t| t.complexity_factor)
        .unwrap_or(1.0);

    let explicit_mode = tracker.plan_tracker.is_active();
    let step_fallback_prior = predictor.stage_baseline_p50_ms(
        tracker.repo_id.as_deref(),
        &tracker.agent,
        tracker.model.as_deref(),
        archetype,
        StageKind::ExplicitStep,
        now_ms,
    );
    let pace_factor_opt = if explicit_mode {
        tracker.plan_tracker.pace_factor(step_fallback_prior)
    } else {
        None
    };

    let stage_elapsed_ms = if !stage_kind.is_active() {
        0
    } else if explicit_mode {
        let fallback_start = tracker
            .active_span
            .as_ref()
            .map(|s| s.started_at_ms)
            .unwrap_or(tracker.started_at_ms);
        tracker
            .plan_tracker
            .active_step_elapsed_ms(now_ms, fallback_start)
    } else {
        let start = tracker
            .active_span
            .as_ref()
            .map(|s| s.started_at_ms)
            .unwrap_or(tracker.started_at_ms);
        now_ms.saturating_sub(start).max(0) as u64
    };

    let turn_start = tracker
        .active_turn
        .as_ref()
        .map(|t| t.started_at_ms)
        .unwrap_or(tracker.started_at_ms);
    let turn_elapsed_ms = if stage_kind == StageKind::Idle {
        0
    } else {
        now_ms.saturating_sub(turn_start).max(0) as u64
    };

    let active_cmd_sig = tracker
        .active_command
        .as_ref()
        .map(|c| c.command_sig.clone());
    let active_cmd_elapsed = tracker
        .active_command
        .as_ref()
        .map(|c| now_ms.saturating_sub(c.started_at_ms).max(0) as u64);

    let ctx = PredictionContext {
        repo_id: tracker.repo_id.clone(),
        agent: tracker.agent.clone(),
        model: tracker.model.clone(),
        archetype,
        stage_kind,
        elapsed_ms: stage_elapsed_ms,
        command_sig: active_cmd_sig.clone(),
        retry_round,
        explicit_step_mode: explicit_mode,
        completed_steps: tracker.plan_tracker.completed_count(),
        total_steps: tracker.plan_tracker.total_count(),
        pace_factor: pace_factor_opt.unwrap_or(1.0),
    };

    let stage_eta: EtaEstimate =
        predictor.predict_stage_at(&ctx, now_ms, complexity_factor, active_cmd_elapsed);

    let rem_step_estimates = explicit_mode
        .then(|| {
            tracker
                .plan_tracker
                .remaining_step_estimates_after_active(step_fallback_prior)
        });

    let turn_progress = predictor.predict_turn_at(
        &ctx,
        &stage_eta,
        turn_elapsed_ms,
        complexity_factor,
        pace_factor_opt,
        rem_step_estimates.as_deref(),
        now_ms,
    );

    let (mode, label, step_index, total_steps) = if explicit_mode && stage_kind.is_active() {
        (
            StageMode::ExplicitStep,
            tracker
                .plan_tracker
                .active_step_label()
                .unwrap_or_else(|| implicit_stage_label(stage_kind).to_string()),
            tracker.plan_tracker.active_step_index().map(|i| i as u32),
            Some(tracker.plan_tracker.total_count()),
        )
    } else if explicit_mode && stage_kind == StageKind::Done {
        let total = tracker.plan_tracker.total_count();
        (
            StageMode::ExplicitStep,
            format!("{total}/{total} 全部计划步骤已完成"),
            None,
            Some(total),
        )
    } else {
        (
            StageMode::ImplicitPhase,
            implicit_stage_label(stage_kind).to_string(),
            None,
            None,
        )
    };

    let mut reason_text = stage_eta.reason_text;
    if let Some(added_note) = tracker.plan_tracker.step_added_annotation() {
        if stage_kind.is_active() && !reason_text.contains(&added_note) {
            reason_text = format!("{reason_text}（{added_note}）");
        }
    }

    let status = match (stage_kind, anomaly) {
        (StageKind::Idle, _) => SessionStatus::Archived,
        (StageKind::Done, _) => SessionStatus::Done,
        (_, Some(AnomalyKind::WaitingApproval)) => SessionStatus::Waiting,
        (_, Some(AnomalyKind::Stalled)) => SessionStatus::Stalled,
        _ => SessionStatus::Running,
    };

    let mascot_state = MascotState::from_stage_and_anomaly(stage_kind, anomaly);

    let mut view = SessionProgressView {
        session_id: tracker.session_id.clone(),
        parent_session_id: tracker.parent_session_id.clone(),
        agent: tracker.agent.clone(),
        host_app: tracker.host_app,
        model: tracker.model.clone(),
        repo_id: tracker.repo_id.clone(),
        repo_name: tracker.repo_name.clone(),
        cwd: tracker.cwd.clone(),
        branch: tracker.branch.clone(),
        title: tracker.title.clone(),
        status,
        archetype,
        anomaly,
        retry_round,
        mascot_state,
        priority_score: 0,
        is_pinned: tracker.view.is_pinned,
        is_demo: tracker.is_demo,
        active_tool: tracker.active_tool.clone(),
        active_command: active_cmd_sig,
        stage_progress: StageProgressView {
            mode,
            stage_kind,
            label,
            step_index,
            total_steps,
            elapsed_ms: stage_elapsed_ms,
            progress_pct: stage_eta.progress_pct,
            eta_p50_ms: stage_eta.p50_ms,
            eta_p80_ms: stage_eta.p80_ms,
            eta_low_ms: stage_eta.low_ms,
            eta_high_ms: stage_eta.high_ms,
            baseline_p50_ms: stage_eta.baseline_p50_ms,
            baseline_p80_ms: stage_eta.baseline_p80_ms,
            is_overrun: stage_eta.is_overrun,
            overrun_ms: stage_eta.overrun_ms,
        },
        turn_progress,
        plan_items: tracker.plan_tracker.items().to_vec(),
        confidence: stage_eta.confidence,
        bucket_level: stage_eta.bucket_level,
        sample_count: stage_eta.sample_count,
        reason_text,
        llm_diagnostic: tracker.llm_diagnostic.clone(),
        similar_sessions: tracker.view.similar_sessions.clone(),
        started_at_ms: tracker.started_at_ms,
        last_event_at_ms: tracker.last_event_at_ms,
        subagent_count: tracker.active_subagents.len() as u32,
    };

    view.priority_score = compute_priority_score(&view);
    view
}

fn default_progress_view(
    event: &AgentEvent,
    repo_name: Option<String>,
    title: String,
    is_demo: bool,
) -> SessionProgressView {
    SessionProgressView {
        session_id: event.session_id.clone(),
        parent_session_id: event.parent_session_id.clone(),
        agent: event.agent.clone(),
        host_app: event.host_app,
        model: event.model.clone(),
        repo_id: event.repo_id.clone(),
        repo_name,
        cwd: event.cwd.clone(),
        branch: event.branch.clone(),
        title,
        status: SessionStatus::Running,
        archetype: TaskArchetype::Unknown,
        anomaly: None,
        retry_round: 0,
        mascot_state: MascotState::IdleSleep,
        priority_score: 0,
        is_pinned: false,
        is_demo,
        active_tool: None,
        active_command: None,
        stage_progress: StageProgressView {
            mode: StageMode::ImplicitPhase,
            stage_kind: StageKind::Idle,
            label: implicit_stage_label(StageKind::Idle).to_string(),
            step_index: None,
            total_steps: None,
            elapsed_ms: 0,
            progress_pct: 0.0,
            eta_p50_ms: 0,
            eta_p80_ms: 0,
            eta_low_ms: 0,
            eta_high_ms: 0,
            baseline_p50_ms: None,
            baseline_p80_ms: None,
            is_overrun: false,
            overrun_ms: 0,
        },
        turn_progress: TurnProgressView {
            completed_units: 0,
            estimated_total_units: 1,
            elapsed_ms: 0,
            progress_pct: 0.0,
            eta_p50_ms: 0,
            eta_p80_ms: 0,
            eta_low_ms: 0,
            eta_high_ms: 0,
            pace_factor: None,
        },
        plan_items: Vec::new(),
        confidence: ConfidenceLevel::Low,
        bucket_level: BucketLevel::L5,
        sample_count: 0,
        reason_text: "当前空闲待命中".to_string(),
        llm_diagnostic: None,
        similar_sessions: Vec::new(),
        started_at_ms: event.timestamp_ms,
        last_event_at_ms: event.timestamp_ms,
        subagent_count: 0,
    }
}

fn extract_normalized_command(event: &AgentEvent) -> Option<String> {
    if let Some(ref sig) = event.command_sig {
        let trimmed = sig.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    event
        .payload_json
        .get("command")
        .or_else(|| event.payload_json.get("cmd"))
        .and_then(|v| v.as_str())
        .and_then(normalize_command)
}

fn derive_repo_name(repo_id: Option<&str>, cwd: Option<&str>) -> Option<String> {
    repo_id
        .or(cwd)
        .and_then(|raw| raw.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn derive_initial_title(event: &AgentEvent, repo_name: Option<&str>) -> String {
    if !event.summary.trim().is_empty() {
        return truncate_title(&event.summary);
    }
    if let Some(repo) = repo_name {
        return repo.to_string();
    }
    format!("{} session", event.agent.as_str())
}

fn truncate_title(raw: &str) -> String {
    let single_line = raw.lines().next().unwrap_or(raw).trim();
    let mut out = String::new();
    for (idx, c) in single_line.chars().enumerate() {
        if idx >= 64 {
            out.push('…');
            break;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{PlanItemStatus, CURRENT_SCHEMA_VERSION};
    use serde_json::json;

    #[allow(clippy::too_many_arguments)]
    fn ev(
        id: &str,
        sess: &str,
        etype: EventType,
        channel: IngestChannel,
        ts: i64,
        raw_tool: Option<&str>,
        cmd_sig: Option<&str>,
        summary: &str,
    ) -> AgentEvent {
        AgentEvent {
            event_id: id.into(),
            schema_version: CURRENT_SCHEMA_VERSION,
            agent: AgentKind::ClaudeCode,
            host_app: HostApp::Terminal,
            model: None,
            session_id: sess.into(),
            parent_session_id: None,
            turn_id: Some("turn_1".into()),
            cwd: Some("/workspace/deepdeep".into()),
            repo_id: Some("bernardleex526/deepdeep".into()),
            branch: Some("main".into()),
            source_pid: None,
            event_type: etype,
            timestamp_ms: ts,
            duration_ms: None,
            summary: summary.into(),
            raw_tool: raw_tool.map(str::to_string),
            command_sig: cmd_sig.map(str::to_string),
            plan_items: None,
            payload_json: json!({}),
            ingest_channel: channel,
        }
    }

    #[test]
    fn dual_channel_hook_and_transcript_dedup_enriches_without_double_counting() {
        let mut engine = StateEngine::new();

        // Hook arrives first without model metadata
        let hook_prompt = ev(
            "hook_1",
            "s1",
            EventType::PromptSubmit,
            IngestChannel::Hook,
            10_000,
            None,
            None,
            "Fix failing unit test",
        );
        engine.ingest(hook_prompt);

        // Transcript arrives 800ms later WITH model metadata -> deduped & enriched
        let mut transcript_prompt = ev(
            "tr_1",
            "s1",
            EventType::PromptSubmit,
            IngestChannel::Transcript,
            10_800,
            None,
            None,
            "Fix failing unit test",
        );
        transcript_prompt.model = Some("claude-sonnet".into());
        engine.ingest(transcript_prompt);

        let view = engine.get_session("s1").unwrap();
        assert_eq!(view.model.as_deref(), Some("claude-sonnet"));

        // Enter Coding
        engine.ingest(ev(
            "hook_2",
            "s1",
            EventType::ToolStart,
            IngestChannel::Hook,
            12_000,
            Some("Edit"),
            None,
            "Edit lib.rs",
        ));
        engine.ingest(ev(
            "hook_3",
            "s1",
            EventType::ToolEnd,
            IngestChannel::Hook,
            13_000,
            Some("Edit"),
            None,
            "Edited lib.rs",
        ));
        assert_eq!(
            engine.get_session("s1").unwrap().stage_progress.stage_kind,
            StageKind::Coding
        );

        // Single Read arrives on Hook AND Transcript 500ms apart -> must NOT count as 2 reads and flip!
        engine.ingest(ev(
            "hook_4",
            "s1",
            EventType::ToolStart,
            IngestChannel::Hook,
            15_000,
            Some("Read"),
            None,
            "Read types.rs",
        ));
        engine.ingest(ev(
            "tr_4",
            "s1",
            EventType::ToolStart,
            IngestChannel::Transcript,
            15_500,
            Some("Read"),
            None,
            "Read types.rs",
        ));
        assert_eq!(
            engine.get_session("s1").unwrap().stage_progress.stage_kind,
            StageKind::Coding,
            "Hook + Transcript duplicate Read must not trigger hysteresis flip"
        );

        // Single ToolFail arrives on both Hook and Transcript -> must NOT double-count into Retrying!
        engine.ingest(ev(
            "hook_5",
            "s1",
            EventType::ToolStart,
            IngestChannel::Hook,
            16_000,
            Some("Bash"),
            Some("cargo test"),
            "Run cargo test",
        ));
        engine.ingest(ev(
            "hook_6",
            "s1",
            EventType::ToolFail,
            IngestChannel::Hook,
            18_000,
            Some("Bash"),
            Some("cargo test"),
            "cargo test failed",
        ));
        engine.ingest(ev(
            "tr_6",
            "s1",
            EventType::ToolFail,
            IngestChannel::Transcript,
            18_900,
            Some("Bash"),
            Some("cargo test"),
            "cargo test failed",
        ));
        let after_single_fail = engine.get_session("s1").unwrap();
        assert_eq!(after_single_fail.retry_round, 0);
        assert_eq!(after_single_fail.anomaly, None);
    }

    #[test]
    fn turn_lifecycle_celebration_decay_and_persistence_drain_queues() {
        let mut engine = StateEngine::new();

        engine.ingest(ev(
            "e1",
            "s1",
            EventType::PromptSubmit,
            IngestChannel::Hook,
            1_000,
            None,
            None,
            "Implement scheduler",
        ));
        engine.ingest(ev(
            "e2",
            "s1",
            EventType::ToolStart,
            IngestChannel::Hook,
            5_000,
            Some("write_to_file"),
            None,
            "Write scheduler.rs",
        ));
        engine.ingest(ev(
            "e3",
            "s1",
            EventType::ToolEnd,
            IngestChannel::Hook,
            12_000,
            Some("write_to_file"),
            None,
            "Wrote scheduler.rs",
        ));
        engine.ingest(ev(
            "e4",
            "s1",
            EventType::ToolStart,
            IngestChannel::Hook,
            13_000,
            Some("Bash"),
            Some("cargo test"),
            "Run cargo test",
        ));
        engine.ingest(ev(
            "e5",
            "s1",
            EventType::ToolEnd,
            IngestChannel::Hook,
            25_000,
            Some("Bash"),
            Some("cargo test"),
            "Tests passed",
        ));

        let done_alerts = engine.ingest(ev(
            "e6",
            "s1",
            EventType::TurnStop,
            IngestChannel::Hook,
            28_000,
            None,
            None,
            "Done",
        ));
        assert_eq!(done_alerts.len(), 1);
        assert_eq!(done_alerts[0].kind, AlertKind::Done);

        let done_view = engine.get_session("s1").unwrap();
        assert_eq!(done_view.stage_progress.stage_kind, StageKind::Done);
        assert_eq!(done_view.stage_progress.progress_pct, 100.0);
        assert_eq!(done_view.turn_progress.progress_pct, 100.0);
        assert_eq!(done_view.mascot_state, MascotState::Celebrating);

        // Before 15s celebration decay -> still Celebrating
        engine.tick(40_000);
        assert_eq!(
            engine.get_session("s1").unwrap().mascot_state,
            MascotState::Celebrating
        );

        // After 15s celebration decay -> Idle / IdleSleep
        engine.tick(43_000);
        let decayed = engine.get_session("s1").unwrap();
        assert_eq!(decayed.stage_progress.stage_kind, StageKind::Idle);
        assert_eq!(decayed.mascot_state, MascotState::IdleSleep);
        assert_eq!(decayed.status, SessionStatus::Archived);

        // Verify persistence drain queues captured spans, turn, command run, and backfilled snapshots
        let batch = engine.drain_persistence_batch();
        assert!(!batch.completed_spans.is_empty());
        assert_eq!(batch.completed_turns.len(), 1);
        assert_eq!(batch.command_runs.len(), 1);
        assert_eq!(batch.command_runs[0].command_sig, "cargo test");
        assert!(!batch.prediction_snapshots.is_empty());
        assert!(batch
            .prediction_snapshots
            .iter()
            .all(|s| s.actual_remaining_ms.is_some()));

        // Predictor learned online from completed command & spans
        assert!(engine
            .predictor()
            .command_p50_ms(Some("bernardleex526/deepdeep"), "cargo test", 45_000)
            .is_some());
    }

    #[test]
    fn simulator_events_do_not_pollute_predictor_or_persistence_queues() {
        let mut engine = StateEngine::new();
        engine.ingest(ev(
            "sim1",
            "sim_s1",
            EventType::PromptSubmit,
            IngestChannel::Simulator,
            1_000,
            None,
            None,
            "Demo run",
        ));
        engine.ingest(ev(
            "sim2",
            "sim_s1",
            EventType::ToolStart,
            IngestChannel::Simulator,
            2_000,
            Some("Bash"),
            Some("cargo test"),
            "Demo test",
        ));
        engine.ingest(ev(
            "sim3",
            "sim_s1",
            EventType::ToolEnd,
            IngestChannel::Simulator,
            20_000,
            Some("Bash"),
            Some("cargo test"),
            "Demo test ok",
        ));
        engine.ingest(ev(
            "sim4",
            "sim_s1",
            EventType::TurnStop,
            IngestChannel::Simulator,
            22_000,
            None,
            None,
            "Demo done",
        ));

        assert_eq!(engine.predictor().bucket_count(), 0);
        assert_eq!(engine.predictor().command_stat_count(), 0);
        assert!(engine.drain_persistence_batch().is_empty());
        assert!(engine.get_session("sim_s1").unwrap().is_demo);

        engine.clear_demo_sessions();
        assert!(engine.active_sessions().is_empty());
    }

    #[test]
    fn alert_cooldown_suppresses_rapid_duplicate_alerts() {
        let mut engine = StateEngine::new();
        engine.set_alert_cooldown_ms(60_000);

        engine.ingest(ev(
            "p1",
            "s1",
            EventType::PromptSubmit,
            IngestChannel::Hook,
            1_000,
            None,
            None,
            "Task",
        ));

        let a1 = engine.ingest(ev(
            "perm1",
            "s1",
            EventType::PermissionRequest,
            IngestChannel::Hook,
            2_000,
            Some("Bash"),
            None,
            "Need permission 1",
        ));
        assert_eq!(a1.len(), 1);
        assert_eq!(a1[0].kind, AlertKind::WaitingApproval);

        // Clear and re-trigger within 60s -> alert suppressed by cooldown, though anomaly state still updates!
        engine.ingest(ev(
            "t1",
            "s1",
            EventType::ToolStart,
            IngestChannel::Hook,
            5_000,
            Some("Bash"),
            None,
            "Approved",
        ));
        let a2 = engine.ingest(ev(
            "perm2",
            "s1",
            EventType::PermissionRequest,
            IngestChannel::Hook,
            10_000,
            Some("Bash"),
            None,
            "Need permission 2",
        ));
        assert!(a2.is_empty());
        assert_eq!(
            engine.get_session("s1").unwrap().anomaly,
            Some(AnomalyKind::WaitingApproval)
        );

        // After 60s cooldown expires -> alert fires again
        engine.ingest(ev(
            "t2",
            "s1",
            EventType::ToolStart,
            IngestChannel::Hook,
            65_000,
            Some("Bash"),
            None,
            "Approved 2",
        ));
        let a3 = engine.ingest(ev(
            "perm3",
            "s1",
            EventType::PermissionRequest,
            IngestChannel::Hook,
            66_000,
            Some("Bash"),
            None,
            "Need permission 3",
        ));
        assert_eq!(a3.len(), 1);
    }

    #[test]
    fn explicit_plan_dynamic_step_addition_surfaces_in_session_view() {
        let mut engine = StateEngine::new();
        let mut e1 = ev(
            "plan1",
            "s_plan",
            EventType::PlanUpdate,
            IngestChannel::Hook,
            1_000,
            Some("TodoWrite"),
            None,
            "Initial plan",
        );
        e1.plan_items = Some(vec![
            PlanItem {
                id: "1".into(),
                label: "探索模块".into(),
                status: PlanItemStatus::InProgress,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(30_000),
                is_added_dynamically: false,
            },
            PlanItem {
                id: "2".into(),
                label: "实现代码".into(),
                status: PlanItemStatus::Pending,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(45_000),
                is_added_dynamically: false,
            },
        ]);
        engine.ingest(e1);

        let mut e2 = ev(
            "plan2",
            "s_plan",
            EventType::PlanUpdate,
            IngestChannel::Hook,
            15_000,
            Some("TodoWrite"),
            None,
            "Expanded plan",
        );
        e2.plan_items = Some(vec![
            PlanItem {
                id: "1".into(),
                label: "探索模块".into(),
                status: PlanItemStatus::Completed,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: None,
                is_added_dynamically: false,
            },
            PlanItem {
                id: "2".into(),
                label: "实现代码".into(),
                status: PlanItemStatus::InProgress,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: None,
                is_added_dynamically: false,
            },
            PlanItem {
                id: "3".into(),
                label: "运行单测".into(),
                status: PlanItemStatus::Pending,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(30_000),
                is_added_dynamically: false,
            },
        ]);
        engine.ingest(e2);

        let view = engine.get_session("s_plan").unwrap();
        assert_eq!(view.stage_progress.mode, StageMode::ExplicitStep);
        assert_eq!(view.stage_progress.label, "2/3 实现代码");
        assert_eq!(view.stage_progress.step_index, Some(1));
        assert_eq!(view.stage_progress.total_steps, Some(3));
        assert!(view.plan_items[2].is_added_dynamically);
        assert!(view.reason_text.contains("计划新增 1 步"));
    }

    #[test]
    fn known_long_command_extends_stall_threshold_and_recovers() {
        let mut engine = StateEngine::new();
        let now = 1_000_000_i64;
        // Teach predictor that `cargo build --release` takes ~100s (P80 >= 100s -> stall threshold >= 180s)
        for i in 0..10 {
            engine.predictor_mut().observe_command_execution(
                Some("bernardleex526/deepdeep"),
                "cargo build --release",
                100_000,
                true,
                now - i * 1_000,
            );
        }

        engine.ingest(ev(
            "p1",
            "s_build",
            EventType::PromptSubmit,
            IngestChannel::Hook,
            now,
            None,
            None,
            "Build release binary",
        ));
        engine.ingest(ev(
            "b1",
            "s_build",
            EventType::ToolStart,
            IngestChannel::Hook,
            now + 1_000,
            Some("Bash"),
            Some("cargo build --release"),
            "Running cargo build --release",
        ));

        // At +90s (> 60s default, < 180s command P80*1.8) -> must NOT falsely stall!
        let a_90 = engine.tick(now + 91_000);
        assert!(a_90.is_empty());
        assert_eq!(engine.get_session("s_build").unwrap().anomaly, None);

        // At +185s (> 180s threshold) -> triggers Stalled + alert!
        let a_185 = engine.tick(now + 186_000);
        assert_eq!(a_185.len(), 1);
        assert_eq!(a_185[0].kind, AlertKind::Stalled);
        assert_eq!(
            engine.get_session("s_build").unwrap().anomaly,
            Some(AnomalyKind::Stalled)
        );

        // Command finishes -> auto-clears Stalled!
        engine.ingest(ev(
            "b2",
            "s_build",
            EventType::ToolEnd,
            IngestChannel::Hook,
            now + 190_000,
            Some("Bash"),
            Some("cargo build --release"),
            "Build finished",
        ));
        assert_eq!(engine.get_session("s_build").unwrap().anomaly, None);
    }

    #[test]
    fn orthogonal_waiting_approval_preserves_underlying_stage_and_retrying() {
        let mut engine = StateEngine::new();
        engine.ingest(ev(
            "p1",
            "s_orth",
            EventType::PromptSubmit,
            IngestChannel::Hook,
            1_000,
            None,
            None,
            "Fix pytest",
        ));
        // Two consecutive verify failures -> enters Verifying + Retrying
        engine.ingest(ev(
            "v1",
            "s_orth",
            EventType::ToolStart,
            IngestChannel::Hook,
            2_000,
            Some("Bash"),
            Some("pytest"),
            "Run pytest",
        ));
        engine.ingest(ev(
            "v2",
            "s_orth",
            EventType::ToolFail,
            IngestChannel::Hook,
            4_000,
            Some("Bash"),
            Some("pytest"),
            "Fail 1",
        ));
        engine.ingest(ev(
            "v3",
            "s_orth",
            EventType::ToolStart,
            IngestChannel::Hook,
            5_000,
            Some("Bash"),
            Some("pytest"),
            "Run pytest again",
        ));
        engine.ingest(ev(
            "v4",
            "s_orth",
            EventType::ToolFail,
            IngestChannel::Hook,
            7_000,
            Some("Bash"),
            Some("pytest"),
            "Fail 2",
        ));
        let before = engine.get_session("s_orth").unwrap();
        assert_eq!(before.stage_progress.stage_kind, StageKind::Verifying);
        assert_eq!(before.anomaly, Some(AnomalyKind::Retrying));
        assert_eq!(before.retry_round, 1);

        // PermissionRequest layers WaitingApproval over Verifying + Retrying
        engine.ingest(ev(
            "perm",
            "s_orth",
            EventType::PermissionRequest,
            IngestChannel::Hook,
            8_000,
            Some("Bash"),
            None,
            "Allow running migration?",
        ));
        let during = engine.get_session("s_orth").unwrap();
        assert_eq!(during.stage_progress.stage_kind, StageKind::Verifying);
        assert_eq!(during.anomaly, Some(AnomalyKind::WaitingApproval));
        assert_eq!(during.mascot_state, MascotState::WaitingApproval);

        // User approves -> WaitingApproval clears, underlying Retrying & Verifying seamlessly restored!
        engine.ingest(ev(
            "v5",
            "s_orth",
            EventType::ToolStart,
            IngestChannel::Hook,
            10_000,
            Some("Bash"),
            Some("pytest"),
            "Re-run pytest after approval",
        ));
        let after = engine.get_session("s_orth").unwrap();
        assert_eq!(after.stage_progress.stage_kind, StageKind::Verifying);
        assert_eq!(after.anomaly, Some(AnomalyKind::Retrying));
        assert_eq!(after.retry_round, 1);
    }

    #[test]
    fn subagents_group_into_parent_and_distinct_commands_are_not_deduped() {
        let mut engine = StateEngine::new();
        engine.ingest(ev(
            "p1",
            "parent_sess",
            EventType::PromptSubmit,
            IngestChannel::Hook,
            1_000,
            None,
            None,
            "Parent task",
        ));

        let mut child_start = ev(
            "c1",
            "child_1",
            EventType::ToolStart,
            IngestChannel::Hook,
            2_000,
            Some("Read"),
            None,
            "Subagent reading",
        );
        child_start.parent_session_id = Some("parent_sess".into());
        engine.ingest(child_start);
        assert_eq!(engine.active_sessions().len(), 1);
        assert_eq!(engine.get_session("parent_sess").unwrap().subagent_count, 1);

        let mut child_stop = ev(
            "c2",
            "child_1",
            EventType::SubagentStop,
            IngestChannel::Hook,
            4_000,
            None,
            None,
            "Subagent done",
        );
        child_stop.parent_session_id = Some("parent_sess".into());
        engine.ingest(child_stop);
        assert_eq!(engine.get_session("parent_sess").unwrap().subagent_count, 0);

        // Distinct commands (`cargo test` via Hook, `cargo clippy` via Transcript 1s later) must NOT dedup
        engine.ingest(ev(
            "h_cmd1",
            "parent_sess",
            EventType::ToolStart,
            IngestChannel::Hook,
            5_000,
            Some("Bash"),
            Some("cargo test"),
            "Run test",
        ));
        engine.ingest(ev(
            "t_cmd2",
            "parent_sess",
            EventType::ToolStart,
            IngestChannel::Transcript,
            6_000,
            Some("Bash"),
            Some("cargo clippy"),
            "Run clippy",
        ));
        assert_eq!(
            engine.get_session("parent_sess").unwrap().active_command.as_deref(),
            Some("cargo clippy")
        );
    }

    #[test]
    fn explicit_plan_emits_single_canonical_span_per_step_and_trains_final_step() {
        let mut engine = StateEngine::new();
        engine.ingest(ev(
            "p1",
            "s_steps",
            EventType::PromptSubmit,
            IngestChannel::Hook,
            1_000,
            None,
            None,
            "Build feature",
        ));

        let mut plan1 = ev(
            "pl1",
            "s_steps",
            EventType::PlanUpdate,
            IngestChannel::Hook,
            2_000,
            Some("TodoWrite"),
            None,
            "Plan created",
        );
        plan1.plan_items = Some(vec![
            PlanItem {
                id: "1".into(),
                label: "编写代码".into(),
                status: PlanItemStatus::InProgress,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(30_000),
                is_added_dynamically: false,
            },
            PlanItem {
                id: "2".into(),
                label: "运行测试".into(),
                status: PlanItemStatus::Pending,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(25_000),
                is_added_dynamically: false,
            },
        ]);
        engine.ingest(plan1);

        // Execute 2 tools during step 1
        engine.ingest(ev(
            "t1",
            "s_steps",
            EventType::ToolStart,
            IngestChannel::Hook,
            4_000,
            Some("Edit"),
            None,
            "Edit a.rs",
        ));
        engine.ingest(ev(
            "t2",
            "s_steps",
            EventType::ToolEnd,
            IngestChannel::Hook,
            8_000,
            Some("Edit"),
            None,
            "Edited a.rs",
        ));
        engine.ingest(ev(
            "t3",
            "s_steps",
            EventType::ToolStart,
            IngestChannel::Hook,
            9_000,
            Some("Edit"),
            None,
            "Edit b.rs",
        ));
        engine.ingest(ev(
            "t4",
            "s_steps",
            EventType::ToolEnd,
            IngestChannel::Hook,
            12_000,
            Some("Edit"),
            None,
            "Edited b.rs",
        ));

        // Complete step 1, start step 2
        let mut plan2 = ev(
            "pl2",
            "s_steps",
            EventType::PlanUpdate,
            IngestChannel::Hook,
            14_000,
            Some("TodoWrite"),
            None,
            "Step 1 done",
        );
        plan2.plan_items = Some(vec![
            PlanItem {
                id: "1".into(),
                label: "编写代码".into(),
                status: PlanItemStatus::Completed,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: None,
                is_added_dynamically: false,
            },
            PlanItem {
                id: "2".into(),
                label: "运行测试".into(),
                status: PlanItemStatus::InProgress,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: None,
                is_added_dynamically: false,
            },
        ]);
        engine.ingest(plan2);

        // Run test during step 2 and finish turn
        engine.ingest(ev(
            "t5",
            "s_steps",
            EventType::ToolStart,
            IngestChannel::Hook,
            15_000,
            Some("Bash"),
            Some("cargo test"),
            "Run cargo test",
        ));
        engine.ingest(ev(
            "t6",
            "s_steps",
            EventType::ToolEnd,
            IngestChannel::Hook,
            24_000,
            Some("Bash"),
            Some("cargo test"),
            "Passed",
        ));
        engine.ingest(ev(
            "stop",
            "s_steps",
            EventType::TurnStop,
            IngestChannel::Hook,
            26_000,
            None,
            None,
            "Done",
        ));

        let spans = engine.drain_completed_spans();
        let step_spans: Vec<&StageSpanRecord> =
            spans.iter().filter(|s| s.step_index.is_some()).collect();
        // Exactly ONE canonical span for step 0 and ONE for step 1 — ZERO duplicates!
        assert_eq!(step_spans.len(), 2, "expected 2 canonical step spans, got {step_spans:?}");
        assert_eq!(step_spans[0].step_index, Some(0));
        assert_eq!(step_spans[0].tool_count, 2);
        assert_eq!(step_spans[1].step_index, Some(1));
        assert_eq!(step_spans[1].tool_count, 1);

        // Verify ExplicitStep bucket trained on BOTH step 0 and final step 1 (via TurnStop)!
        let est = engine.predictor().predict_stage_at(
            &PredictionContext {
                repo_id: Some("bernardleex526/deepdeep".into()),
                agent: AgentKind::ClaudeCode,
                model: None,
                archetype: TaskArchetype::Feature,
                stage_kind: StageKind::ExplicitStep,
                elapsed_ms: 0,
                command_sig: None,
                retry_round: 0,
                explicit_step_mode: true,
                completed_steps: 0,
                total_steps: 2,
                pace_factor: 1.0,
            },
            30_000,
            1.0,
            None,
        );
        assert_eq!(est.bucket_level, BucketLevel::L1);
        assert_eq!(est.sample_count, 2);
    }

    #[test]
    fn task_create_and_task_update_upsert_incrementally_in_state_engine() {
        let mut engine = StateEngine::new();
        engine.ingest(ev(
            "p1",
            "s_inc",
            EventType::PromptSubmit,
            IngestChannel::Hook,
            1_000,
            None,
            None,
            "Implement feature",
        ));

        let mut c1 = ev(
            "tc1",
            "s_inc",
            EventType::PlanUpdate,
            IngestChannel::Hook,
            2_000,
            Some("TaskCreate"),
            None,
            "Create task 1",
        );
        c1.plan_items = Some(vec![PlanItem {
            id: "task_a".into(),
            label: "调研代码".into(),
            status: PlanItemStatus::Pending,
            started_at_ms: None,
            ended_at_ms: None,
            elapsed_ms: None,
            estimated_ms: None,
            is_added_dynamically: false,
        }]);
        engine.ingest(c1);

        let mut c2 = ev(
            "tc2",
            "s_inc",
            EventType::PlanUpdate,
            IngestChannel::Hook,
            3_000,
            Some("TaskCreate"),
            None,
            "Create task 2",
        );
        c2.plan_items = Some(vec![PlanItem {
            id: "task_b".into(),
            label: "编写测试".into(),
            status: PlanItemStatus::Pending,
            started_at_ms: None,
            ended_at_ms: None,
            elapsed_ms: None,
            estimated_ms: None,
            is_added_dynamically: false,
        }]);
        engine.ingest(c2);

        let mut u1 = ev(
            "tu1",
            "s_inc",
            EventType::PlanUpdate,
            IngestChannel::Hook,
            12_000,
            Some("TaskUpdate"),
            None,
            "Complete task_a",
        );
        u1.plan_items = Some(vec![PlanItem {
            id: "task_a".into(),
            label: "TaskUpdate".into(),
            status: PlanItemStatus::Completed,
            started_at_ms: None,
            ended_at_ms: None,
            elapsed_ms: None,
            estimated_ms: None,
            is_added_dynamically: false,
        }]);
        engine.ingest(u1);

        let view = engine.get_session("s_inc").unwrap();
        assert_eq!(view.plan_items.len(), 2);
        assert_eq!(view.plan_items[0].label, "调研代码");
        assert_eq!(view.plan_items[0].status, PlanItemStatus::Completed);
        assert_eq!(view.plan_items[1].label, "编写测试");
        assert_eq!(view.stage_progress.label, "2/2 编写测试");
    }

    #[test]
    fn subagent_progress_clears_stalled_parent_immediately() {
        let mut engine = StateEngine::new();
        engine.ingest(ev(
            "p1",
            "parent_stall",
            EventType::PromptSubmit,
            IngestChannel::Hook,
            1_000,
            None,
            None,
            "Run parallel investigation",
        ));
        engine.ingest(ev(
            "p2",
            "parent_stall",
            EventType::ToolStart,
            IngestChannel::Hook,
            2_000,
            Some("Edit"),
            None,
            "Start coding",
        ));

        // Cross 60s silence threshold -> parent enters Stalled
        let stall_alerts = engine.tick(65_000);
        assert_eq!(stall_alerts.len(), 1);
        assert_eq!(stall_alerts[0].kind, AlertKind::Stalled);
        let stalled_view = engine.get_session("parent_stall").unwrap();
        assert_eq!(stalled_view.anomaly, Some(AnomalyKind::Stalled));
        assert_eq!(stalled_view.status, SessionStatus::Stalled);

        // Child subagent emits progress at t=66_000 -> MUST clear Stalled and refresh view immediately!
        let mut sub_ev = ev(
            "sub_1",
            "child_worker",
            EventType::ToolStart,
            IngestChannel::Hook,
            66_000,
            Some("Grep"),
            None,
            "Subagent searching codebase",
        );
        sub_ev.parent_session_id = Some("parent_stall".into());
        engine.ingest(sub_ev);

        let recovered = engine.get_session("parent_stall").unwrap();
        assert_eq!(recovered.anomaly, None);
        assert_eq!(recovered.status, SessionStatus::Running);
        assert_eq!(recovered.mascot_state, MascotState::Coding);
        assert_eq!(recovered.subagent_count, 1);

        // Subsequent tick at t=67_000 stays unstalled
        engine.tick(67_000);
        assert_eq!(engine.get_session("parent_stall").unwrap().anomaly, None);
    }
}
