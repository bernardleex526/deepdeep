//! Two-layer adaptive stage recognition (DESIGN.md Section 4.1):
//! - **Layer 1 (`PlanTracker`)**: Explicit plan step tracking (`TodoWrite`, `TaskCreate`,
//!   `TaskUpdate`, `update_steps`, `update_plan`) with per-step timestamps, dynamic step
//!   addition detection, and damped pace factor computation.
//! - **Layer 2 (`ImplicitPhaseClassifier`)**: Implicit 5-phase classifier (`Exploring`,
//!   `Planning`, `Coding`, `Verifying`, `Summarizing`) with anti-flicker hysteresis.

use std::collections::HashSet;

use crate::event::{AgentEvent, EventType, PlanItem, PlanItemStatus, StageKind};
use crate::predictor::cmd_norm::{classify_command_stage, normalize_command};
use crate::predictor::survival::{compute_pace_factor, PACE_DAMPING_LAMBDA_MS};

/// Explicit plan tool names across Claude Code, Codex, and Antigravity (DESIGN.md Section 4.1).
const EXPLICIT_PLAN_TOOLS: &[&str] = &[
    "todowrite",
    "todo_write",
    "taskcreate",
    "task_create",
    "taskupdate",
    "task_update",
    "update_steps",
    "update_plan",
    "write_plan",
];

/// Delta produced when applying a new explicit plan snapshot.
#[derive(Debug, Clone, Default)]
pub struct PlanUpdateDelta {
    /// Number of brand-new steps added dynamically after the initial plan was established.
    pub newly_added_steps: u32,
    /// Steps that transitioned into `Completed` / `Skipped` / `Failed` on this update.
    pub newly_completed_steps: Vec<(usize, PlanItem)>,
    /// Whether the active step index changed on this update.
    pub active_step_changed: bool,
}

/// Layer 1 explicit plan tracker maintaining ordered [`PlanItem`] state, per-step timing,
/// dynamic step additions, and damped pace factor.
#[derive(Debug, Clone, Default)]
pub struct PlanTracker {
    items: Vec<PlanItem>,
    active_step_index: Option<usize>,
    initialized: bool,
    known_step_keys: HashSet<String>,
    added_steps_count: u32,
}

impl PlanTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resets plan state for a fresh turn.
    pub fn reset(&mut self) {
        self.items.clear();
        self.active_step_index = None;
        self.initialized = false;
        self.known_step_keys.clear();
        self.added_steps_count = 0;
    }

    /// Returns whether an active explicit plan has been established for the current turn.
    pub fn is_active(&self) -> bool {
        !self.items.is_empty()
    }

    /// Returns the ordered list of tracked plan items.
    pub fn items(&self) -> &[PlanItem] {
        &self.items
    }

    /// Returns the 0-based active step index, if any step is in progress or pending.
    pub fn active_step_index(&self) -> Option<usize> {
        self.active_step_index
    }

    /// Returns the currently active [`PlanItem`], if any.
    pub fn active_step(&self) -> Option<&PlanItem> {
        self.active_step_index.and_then(|idx| self.items.get(idx))
    }

    /// Count of completed (or skipped) plan items.
    pub fn completed_count(&self) -> u32 {
        self.items
            .iter()
            .filter(|i| matches!(i.status, PlanItemStatus::Completed | PlanItemStatus::Skipped))
            .count() as u32
    }

    /// Total count of plan items.
    pub fn total_count(&self) -> u32 {
        self.items.len() as u32
    }

    /// Number of steps dynamically added after the initial plan snapshot.
    pub fn added_steps_count(&self) -> u32 {
        self.added_steps_count
    }

    /// Gentle UI annotation when steps were added mid-turn (e.g. `"计划新增 1 步"`).
    pub fn step_added_annotation(&self) -> Option<String> {
        (self.added_steps_count > 0).then(|| format!("计划新增 {} 步", self.added_steps_count))
    }

    /// Applies a new snapshot of [`PlanItem`]s at `now_ms`, preserving timing metadata,
    /// detecting dynamically inserted steps, and tracking step completions.
    pub fn apply_update(
        &mut self,
        incoming: &[PlanItem],
        now_ms: i64,
        default_step_estimate_ms: u64,
    ) -> PlanUpdateDelta {
        if incoming.is_empty() {
            return PlanUpdateDelta::default();
        }

        let prev_active = self.active_step_index;
        let prev_items = std::mem::take(&mut self.items);
        let was_initialized = self.initialized;

        let mut delta = PlanUpdateDelta::default();
        let mut updated = Vec::with_capacity(incoming.len());

        for (idx, raw) in incoming.iter().enumerate() {
            let key = plan_item_key(raw);
            let existing = prev_items
                .iter()
                .find(|p| (!raw.id.is_empty() && p.id == raw.id) || p.label == raw.label);

            let mut item = raw.clone();
            if item.id.is_empty() {
                item.id = format!("step_{}", idx + 1);
            }

            if let Some(prev) = existing {
                // Preserve timing and prior dynamic flag.
                item.started_at_ms = prev.started_at_ms.or(item.started_at_ms);
                item.ended_at_ms = item.ended_at_ms.or(prev.ended_at_ms);
                item.elapsed_ms = item.elapsed_ms.or(prev.elapsed_ms);
                item.estimated_ms = prev
                    .estimated_ms
                    .or(item.estimated_ms)
                    .or(Some(default_step_estimate_ms));
                item.is_added_dynamically = prev.is_added_dynamically || item.is_added_dynamically;

                if item.status == PlanItemStatus::InProgress && item.started_at_ms.is_none() {
                    item.started_at_ms = Some(now_ms);
                }

                let was_terminal = matches!(
                    prev.status,
                    PlanItemStatus::Completed | PlanItemStatus::Skipped | PlanItemStatus::Failed
                );
                let is_terminal = matches!(
                    item.status,
                    PlanItemStatus::Completed | PlanItemStatus::Skipped | PlanItemStatus::Failed
                );

                if is_terminal {
                    let ended = item.ended_at_ms.unwrap_or(now_ms);
                    item.ended_at_ms = Some(ended);
                    if item.elapsed_ms.is_none() {
                        if let Some(started) = item.started_at_ms {
                            item.elapsed_ms = Some(ended.saturating_sub(started).max(0) as u64);
                        }
                    }
                    if !was_terminal {
                        delta.newly_completed_steps.push((idx, item.clone()));
                    }
                }
            } else {
                // Brand-new step
                item.estimated_ms = item.estimated_ms.or(Some(default_step_estimate_ms));
                if was_initialized && !self.known_step_keys.contains(&key) {
                    item.is_added_dynamically = true;
                    self.added_steps_count = self.added_steps_count.saturating_add(1);
                    delta.newly_added_steps = delta.newly_added_steps.saturating_add(1);
                }
                if item.status == PlanItemStatus::InProgress && item.started_at_ms.is_none() {
                    item.started_at_ms = Some(now_ms);
                }
                if matches!(
                    item.status,
                    PlanItemStatus::Completed | PlanItemStatus::Skipped | PlanItemStatus::Failed
                ) {
                    let ended = item.ended_at_ms.unwrap_or(now_ms);
                    item.ended_at_ms = Some(ended);
                    if item.elapsed_ms.is_none() {
                        item.elapsed_ms = item
                            .started_at_ms
                            .map(|s| ended.saturating_sub(s).max(0) as u64);
                    }
                    delta.newly_completed_steps.push((idx, item.clone()));
                }
            }

            self.known_step_keys.insert(key);
            updated.push(item);
        }

        // Determine active step index: first InProgress, else first Pending.
        let new_active = updated
            .iter()
            .position(|i| i.status == PlanItemStatus::InProgress)
            .or_else(|| {
                updated
                    .iter()
                    .position(|i| i.status == PlanItemStatus::Pending)
            });

        // Stamp `started_at_ms` whenever a step (InProgress or fallback Pending) becomes active.
        if let Some(idx) = new_active {
            if updated[idx].started_at_ms.is_none() {
                updated[idx].started_at_ms = Some(now_ms);
            }
        }

        self.items = updated;
        self.active_step_index = new_active;
        self.initialized = true;
        delta.active_step_changed = prev_active != new_active;
        delta
    }

    /// Upserts single-item incremental task events (`TaskCreate` / `TaskUpdate`) by `id` without
    /// wiping other existing plan items, preserving existing non-empty labels when an update
    /// carries an empty or placeholder label (e.g. `"TaskUpdate"`).
    pub fn apply_incremental_update(
        &mut self,
        incoming: &[PlanItem],
        now_ms: i64,
        default_step_estimate_ms: u64,
    ) -> PlanUpdateDelta {
        if incoming.is_empty() {
            return PlanUpdateDelta::default();
        }

        let prev_active = self.active_step_index;
        let had_started_work = self.initialized
            && self
                .items
                .iter()
                .any(|i| i.status != PlanItemStatus::Pending);
        let mut delta = PlanUpdateDelta::default();

        for raw in incoming {
            let match_idx = self.items.iter().position(|p| {
                (!raw.id.is_empty() && p.id == raw.id)
                    || (raw.id.is_empty()
                        && !is_placeholder_task_label(&raw.label)
                        && p.label == raw.label)
            });

            if let Some(idx) = match_idx {
                let item = &mut self.items[idx];
                let was_terminal = matches!(
                    item.status,
                    PlanItemStatus::Completed | PlanItemStatus::Skipped | PlanItemStatus::Failed
                );
                if !is_placeholder_task_label(&raw.label) {
                    item.label = raw.label.clone();
                }
                item.status = raw.status;
                item.started_at_ms = item.started_at_ms.or(raw.started_at_ms);
                item.ended_at_ms = raw.ended_at_ms.or(item.ended_at_ms);
                item.elapsed_ms = raw.elapsed_ms.or(item.elapsed_ms);
                item.estimated_ms = item
                    .estimated_ms
                    .or(raw.estimated_ms)
                    .or(Some(default_step_estimate_ms));

                if item.status == PlanItemStatus::InProgress && item.started_at_ms.is_none() {
                    item.started_at_ms = Some(now_ms);
                }

                let is_terminal = matches!(
                    item.status,
                    PlanItemStatus::Completed | PlanItemStatus::Skipped | PlanItemStatus::Failed
                );
                if is_terminal {
                    let ended = item.ended_at_ms.unwrap_or(now_ms);
                    item.ended_at_ms = Some(ended);
                    if item.elapsed_ms.is_none() {
                        if let Some(started) = item.started_at_ms {
                            item.elapsed_ms = Some(ended.saturating_sub(started).max(0) as u64);
                        }
                    }
                    if !was_terminal {
                        delta.newly_completed_steps.push((idx, item.clone()));
                    }
                }
            } else {
                let mut item = raw.clone();
                if item.id.is_empty() {
                    item.id = format!("step_{}", self.items.len() + 1);
                }
                let key = plan_item_key(&item);
                item.estimated_ms = item.estimated_ms.or(Some(default_step_estimate_ms));
                if had_started_work && !self.known_step_keys.contains(&key) {
                    item.is_added_dynamically = true;
                    self.added_steps_count = self.added_steps_count.saturating_add(1);
                    delta.newly_added_steps = delta.newly_added_steps.saturating_add(1);
                }
                if item.status == PlanItemStatus::InProgress && item.started_at_ms.is_none() {
                    item.started_at_ms = Some(now_ms);
                }
                let new_idx = self.items.len();
                if matches!(
                    item.status,
                    PlanItemStatus::Completed | PlanItemStatus::Skipped | PlanItemStatus::Failed
                ) {
                    let ended = item.ended_at_ms.unwrap_or(now_ms);
                    item.ended_at_ms = Some(ended);
                    if item.elapsed_ms.is_none() {
                        item.elapsed_ms = item
                            .started_at_ms
                            .map(|s| ended.saturating_sub(s).max(0) as u64);
                    }
                    delta.newly_completed_steps.push((new_idx, item.clone()));
                }
                self.known_step_keys.insert(key);
                self.items.push(item);
            }
        }

        let new_active = self
            .items
            .iter()
            .position(|i| i.status == PlanItemStatus::InProgress)
            .or_else(|| {
                self.items
                    .iter()
                    .position(|i| i.status == PlanItemStatus::Pending)
            });

        if let Some(idx) = new_active {
            if self.items[idx].started_at_ms.is_none() {
                self.items[idx].started_at_ms = Some(now_ms);
            }
        }

        self.active_step_index = new_active;
        self.initialized = true;
        delta.active_step_changed = prev_active != new_active;
        delta
    }

    /// Marks all remaining active/pending steps complete upon `TurnStop`.
    pub fn mark_all_completed(&mut self, now_ms: i64) {
        for item in &mut self.items {
            if matches!(
                item.status,
                PlanItemStatus::InProgress | PlanItemStatus::Pending
            ) {
                item.status = PlanItemStatus::Completed;
                item.ended_at_ms = Some(now_ms);
                if let Some(started) = item.started_at_ms {
                    if item.elapsed_ms.is_none() {
                        item.elapsed_ms = Some(now_ms.saturating_sub(started).max(0) as u64);
                    }
                }
            }
        }
        self.active_step_index = None;
    }

    /// Computes the elapsed duration in milliseconds for the currently active step at `now_ms`.
    pub fn active_step_elapsed_ms(&self, now_ms: i64, fallback_started_ms: i64) -> u64 {
        let start = self
            .active_step()
            .and_then(|s| s.started_at_ms)
            .unwrap_or(fallback_started_ms);
        now_ms.saturating_sub(start).max(0) as u64
    }

    /// Computes the damped pace factor `alpha in [0.4, 2.5]` from completed steps' actual vs
    /// prior estimated durations (DESIGN.md Section 5.3).
    pub fn pace_factor(&self, fallback_step_prior_ms: u64) -> Option<f64> {
        let mut actual_sum = 0u64;
        let mut expected_sum = 0u64;
        let mut counted = 0u32;

        for item in &self.items {
            if item.status == PlanItemStatus::Completed {
                if let Some(actual) = item.elapsed_ms.filter(|&d| d > 0) {
                    let expected = item
                        .estimated_ms
                        .filter(|&e| e > 0)
                        .unwrap_or(fallback_step_prior_ms.max(10_000));
                    actual_sum = actual_sum.saturating_add(actual);
                    expected_sum = expected_sum.saturating_add(expected);
                    counted += 1;
                }
            }
        }

        if counted == 0 {
            return None;
        }
        Some(compute_pace_factor(
            actual_sum,
            expected_sum,
            PACE_DAMPING_LAMBDA_MS,
        ))
    }

    /// Returns prior duration estimates for pending steps strictly after the currently active step.
    pub fn remaining_step_estimates_after_active(&self, fallback_step_prior_ms: u64) -> Vec<u64> {
        let active_idx = self.active_step_index;
        self.items
            .iter()
            .enumerate()
            .filter(|(idx, item)| {
                Some(*idx) != active_idx
                    && matches!(item.status, PlanItemStatus::Pending | PlanItemStatus::InProgress)
            })
            .map(|(_, item)| {
                item.estimated_ms
                    .filter(|&e| e > 0)
                    .unwrap_or(fallback_step_prior_ms)
            })
            .collect()
    }

    /// Formats the primary display label for the active step (e.g. `"3/6 编写 ETA 预测模块"`).
    pub fn active_step_label(&self) -> Option<String> {
        let idx = self.active_step_index?;
        let item = self.items.get(idx)?;
        let total = self.items.len();
        Some(format!("{}/{} {}", idx + 1, total, item.label))
    }

    /// Infers a semantic [`StageKind`] from the active explicit step's label (for mascot animation
    /// and ETA prior selection when no tool overrides it).
    pub fn infer_active_step_stage(&self) -> Option<StageKind> {
        let item = self.active_step()?;
        Some(infer_stage_from_step_label(&item.label))
    }
}

/// Checks whether `event` represents an explicit plan update tool or payload.
pub fn is_explicit_plan_event(event: &AgentEvent) -> bool {
    if event.event_type == EventType::PlanUpdate || event.plan_items.is_some() {
        return true;
    }
    event.raw_tool.as_deref().is_some_and(|tool| {
        let lower = tool.trim().to_ascii_lowercase();
        EXPLICIT_PLAN_TOOLS.contains(&lower.as_str())
    })
}

/// Returns `true` for incremental single-item task tools (`TaskCreate` / `TaskUpdate`)
/// that upsert into an existing plan rather than replacing the whole step list.
pub fn is_incremental_plan_tool(raw_tool: Option<&str>) -> bool {
    raw_tool.is_some_and(|tool| {
        matches!(
            tool.trim().to_ascii_lowercase().as_str(),
            "taskcreate" | "task_create" | "taskupdate" | "task_update"
        )
    })
}

fn is_placeholder_task_label(label: &str) -> bool {
    let trimmed = label.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("taskupdate")
        || trimmed.eq_ignore_ascii_case("taskcreate")
        || trimmed.eq_ignore_ascii_case("task_update")
        || trimmed.eq_ignore_ascii_case("task_create")
}

/// Infers a semantic [`StageKind`] from a step title/label.
pub fn infer_stage_from_step_label(label: &str) -> StageKind {
    let lower = label.to_ascii_lowercase();
    if contains_any(
        &lower,
        &[
            "test", "verify", "lint", "build", "check", "ci", "pytest", "cargo test", "测试",
            "验证", "编译", "构建", "检查",
        ],
    ) {
        return StageKind::Verifying;
    }
    if contains_any(
        &lower,
        &[
            "summar", "report", "deliver", "wrap up", "changelog", "总结", "汇总", "交付",
            "整理改动",
        ],
    ) {
        return StageKind::Summarizing;
    }
    if contains_any(
        &lower,
        &[
            "plan", "design", "architect", "spec", "schema", "规划", "设计", "方案", "拆解",
        ],
    ) {
        return StageKind::Planning;
    }
    if contains_any(
        &lower,
        &[
            "explor", "inspect", "read", "search", "audit", "investig", "调研", "探索", "排查",
            "定位", "分析",
        ],
    ) {
        return StageKind::Exploring;
    }
    if contains_any(
        &lower,
        &[
            "implement", "write", "edit", "code", "fix", "refactor", "create", "add", "update",
            "编写", "实现", "修改", "修复", "重构", "开发", "补齐",
        ],
    ) {
        return StageKind::Coding;
    }
    StageKind::ExplicitStep
}

fn plan_item_key(item: &PlanItem) -> String {
    if !item.id.trim().is_empty() {
        item.id.trim().to_string()
    } else {
        item.label.trim().to_string()
    }
}

/// Result of feeding one canonical event into [`ImplicitPhaseClassifier`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseTransition {
    pub previous_stage: StageKind,
    pub current_stage: StageKind,
    pub flipped: bool,
    pub candidate_stage: Option<StageKind>,
    pub sub_action: Option<String>,
}

/// Layer 2 implicit 5-phase classifier with hysteresis (DESIGN.md Section 4.1).
///
/// Prevents flickering when an agent briefly reads a file during `Coding`: a single stray
/// `Exploring` call updates `current_sub_action` without flipping `current_stage`; `>= 2`
/// consecutive calls (or an explicit key lifecycle transition) flips the primary stage.
#[derive(Debug, Clone)]
pub struct ImplicitPhaseClassifier {
    current_stage: StageKind,
    pending_stage: Option<StageKind>,
    pending_streak: u32,
    current_sub_action: Option<String>,
    /// Tracks the last started tool so its matching `ToolEnd`/`ToolFail` does not double-count
    /// toward the hysteresis streak.
    active_started_tool: Option<String>,
    has_ever_coded: bool,
    has_ever_verified: bool,
}

impl Default for ImplicitPhaseClassifier {
    fn default() -> Self {
        Self::new()
    }
}

impl ImplicitPhaseClassifier {
    pub fn new() -> Self {
        Self {
            current_stage: StageKind::Idle,
            pending_stage: None,
            pending_streak: 0,
            current_sub_action: None,
            active_started_tool: None,
            has_ever_coded: false,
            has_ever_verified: false,
        }
    }

    pub fn current_stage(&self) -> StageKind {
        self.current_stage
    }

    pub fn current_sub_action(&self) -> Option<&str> {
        self.current_sub_action.as_deref()
    }

    pub fn pending_stage(&self) -> Option<StageKind> {
        self.pending_stage
    }

    pub fn pending_streak(&self) -> u32 {
        self.pending_streak
    }

    /// Resets transient turn counters when a new turn begins.
    pub fn start_new_turn(&mut self) {
        self.pending_stage = None;
        self.pending_streak = 0;
        self.active_started_tool = None;
        self.has_ever_coded = false;
        self.has_ever_verified = false;
    }

    /// Forces the stage directly (e.g., on celebration decay back to `Idle`).
    pub fn force_stage(&mut self, stage: StageKind) {
        self.current_stage = stage;
        self.pending_stage = None;
        self.pending_streak = 0;
        if stage == StageKind::Idle {
            self.current_sub_action = None;
            self.active_started_tool = None;
        }
    }

    /// Processes a canonical [`AgentEvent`] and returns the resulting [`PhaseTransition`].
    pub fn observe(&mut self, event: &AgentEvent, last_verify_failed: bool) -> PhaseTransition {
        let prev = self.current_stage;

        // Ignore non-stage-bearing control events
        if matches!(
            event.event_type,
            EventType::PermissionRequest | EventType::Notification | EventType::SubagentStop
        ) {
            return PhaseTransition {
                previous_stage: prev,
                current_stage: self.current_stage,
                flipped: false,
                candidate_stage: None,
                sub_action: self.current_sub_action.clone(),
            };
        }

        if matches!(event.event_type, EventType::TurnStop | EventType::SessionEnd) {
            self.current_stage = StageKind::Done;
            self.pending_stage = None;
            self.pending_streak = 0;
            self.active_started_tool = None;
            return PhaseTransition {
                previous_stage: prev,
                current_stage: StageKind::Done,
                flipped: prev != StageKind::Done,
                candidate_stage: Some(StageKind::Done),
                sub_action: self.current_sub_action.clone(),
            };
        }

        if event.event_type == EventType::SessionStart {
            return PhaseTransition {
                previous_stage: prev,
                current_stage: self.current_stage,
                flipped: false,
                candidate_stage: None,
                sub_action: self.current_sub_action.clone(),
            };
        }

        // Prevent `ToolEnd`/`ToolFail` from double-counting a tool already counted at `ToolStart`.
        let is_completion_of_active_tool = matches!(
            event.event_type,
            EventType::ToolEnd | EventType::ToolFail
        ) && self.active_started_tool.as_deref().is_some_and(|started| {
            event
                .raw_tool
                .as_deref()
                .map(|t| t.eq_ignore_ascii_case(started))
                .unwrap_or(true)
        });

        match event.event_type {
            EventType::ToolStart => {
                self.active_started_tool = event.raw_tool.clone();
            }
            EventType::ToolEnd | EventType::ToolFail => {
                if is_completion_of_active_tool {
                    self.active_started_tool = None;
                }
            }
            _ => {
                self.active_started_tool = None;
            }
        }

        let candidate = classify_event_signal(event, self.current_stage, self.has_ever_coded);
        if !event.summary.trim().is_empty() {
            self.current_sub_action = Some(event.summary.trim().to_string());
        } else if let Some(ref tool) = event.raw_tool {
            self.current_sub_action = Some(tool.clone());
        }

        if is_completion_of_active_tool {
            return PhaseTransition {
                previous_stage: prev,
                current_stage: self.current_stage,
                flipped: false,
                candidate_stage: candidate,
                sub_action: self.current_sub_action.clone(),
            };
        }

        let Some(cand) = candidate else {
            return PhaseTransition {
                previous_stage: prev,
                current_stage: self.current_stage,
                flipped: false,
                candidate_stage: None,
                sub_action: self.current_sub_action.clone(),
            };
        };

        if cand == self.current_stage {
            // Confirmed current stage: clear any stray pending hysteresis counter.
            self.pending_stage = None;
            self.pending_streak = 0;
            return PhaseTransition {
                previous_stage: prev,
                current_stage: self.current_stage,
                flipped: false,
                candidate_stage: Some(cand),
                sub_action: self.current_sub_action.clone(),
            };
        }

        let immediate = self.is_immediate_transition(prev, cand, event, last_verify_failed);
        if immediate {
            self.commit_stage(cand);
        } else {
            if self.pending_stage == Some(cand) {
                self.pending_streak = self.pending_streak.saturating_add(1);
            } else {
                self.pending_stage = Some(cand);
                self.pending_streak = 1;
            }
            if self.pending_streak >= 2 {
                self.commit_stage(cand);
            }
        }

        PhaseTransition {
            previous_stage: prev,
            current_stage: self.current_stage,
            flipped: self.current_stage != prev,
            candidate_stage: Some(cand),
            sub_action: self.current_sub_action.clone(),
        }
    }

    fn commit_stage(&mut self, next: StageKind) {
        self.current_stage = next;
        self.pending_stage = None;
        self.pending_streak = 0;
        if next == StageKind::Coding {
            self.has_ever_coded = true;
        }
        if next == StageKind::Verifying {
            self.has_ever_verified = true;
        }
    }

    fn is_immediate_transition(
        &self,
        from: StageKind,
        to: StageKind,
        event: &AgentEvent,
        last_verify_failed: bool,
    ) -> bool {
        // Leaving Idle/Done or receiving a brand-new prompt is always immediate.
        if matches!(from, StageKind::Idle | StageKind::Done)
            || event.event_type == EventType::PromptSubmit
        {
            return true;
        }

        // Explicit plan events immediately enter Planning (when not already coding/verifying)
        if event.event_type == EventType::PlanUpdate && matches!(from, StageKind::Exploring) {
            return true;
        }

        match (from, to) {
            // Key forward transitions: first edit -> Coding, coding/exploring/planning -> Verifying.
            (StageKind::Exploring | StageKind::Planning, StageKind::Coding) => true,
            (
                StageKind::Exploring | StageKind::Planning | StageKind::Coding,
                StageKind::Verifying,
            ) => true,
            // Editing code after verification (bugfix cycle) immediately enters Coding.
            (StageKind::Verifying, StageKind::Coding) => true,
            // Assistant summary right after a passing verification immediately enters Summarizing.
            (StageKind::Verifying, StageKind::Summarizing) => !last_verify_failed,
            // Returning from Summarizing to active work on a real tool call is immediate.
            (StageKind::Summarizing, StageKind::Coding | StageKind::Verifying) => true,
            // Entering Planning via explicit Plan tool while Exploring is immediate.
            (StageKind::Exploring, StageKind::Planning) => true,
            // Stray backward/lateral reads (`Coding -> Exploring`, `Verifying -> Exploring`,
            // `Planning -> Exploring`, single `AssistantText` during `Coding`/`Exploring`)
            // are hysteresis-protected (>= 2 consecutive calls).
            _ => false,
        }
    }
}

/// Classifies one canonical [`AgentEvent`] into a candidate implicit [`StageKind`].
pub fn classify_event_signal(
    event: &AgentEvent,
    current_stage: StageKind,
    has_ever_coded: bool,
) -> Option<StageKind> {
    match event.event_type {
        EventType::PromptSubmit => {
            let lower = event.summary.to_ascii_lowercase();
            if contains_any(
                &lower,
                &["plan ", "design ", "architect", "规划", "设计方案", "架构"],
            ) {
                Some(StageKind::Planning)
            } else {
                Some(StageKind::Exploring)
            }
        }
        EventType::PlanUpdate => Some(StageKind::Planning),
        EventType::TurnStop | EventType::SessionEnd => Some(StageKind::Done),
        EventType::AssistantText => {
            if matches!(current_stage, StageKind::Idle | StageKind::Done) {
                Some(StageKind::Exploring)
            } else {
                Some(StageKind::Summarizing)
            }
        }
        EventType::ToolStart | EventType::ToolEnd | EventType::ToolFail => {
            // 1. Check command signature (explicit or extracted from payload_json["command"]).
            let cmd_sig = event.command_sig.clone().or_else(|| {
                event
                    .payload_json
                    .get("command")
                    .or_else(|| event.payload_json.get("cmd"))
                    .and_then(|v| v.as_str())
                    .and_then(normalize_command)
            });
            if let Some(ref sig) = cmd_sig {
                if let Some(stage) = classify_command_stage(sig) {
                    return Some(stage);
                }
            }

            // 2. Check normalized raw_tool name.
            if let Some(tool) = event.raw_tool.as_deref() {
                let lower = tool.trim().to_ascii_lowercase();
                if EXPLICIT_PLAN_TOOLS.contains(&lower.as_str())
                    || matches!(lower.as_str(), "enterplanmode" | "exitplanmode" | "plan")
                {
                    return Some(StageKind::Planning);
                }
                if is_edit_tool(&lower) {
                    // Writing a design/plan doc before coding counts as Planning.
                    if !has_ever_coded && is_plan_document_event(event) {
                        return Some(StageKind::Planning);
                    }
                    return Some(StageKind::Coding);
                }
                if is_verify_tool(&lower) {
                    return Some(StageKind::Verifying);
                }
                if is_explore_tool(&lower) {
                    return Some(StageKind::Exploring);
                }
                if is_shell_tool(&lower) {
                    // Fallback heuristics from summary if shell command wasn't recognized.
                    let sum_lower = event.summary.to_ascii_lowercase();
                    if contains_any(
                        &sum_lower,
                        &["test", "lint", "build", "clippy", "check", "pytest", "测试", "编译"],
                    ) {
                        return Some(StageKind::Verifying);
                    }
                    if contains_any(&sum_lower, &["git status", "git diff", "git log", "grep", "find"]) {
                        return Some(StageKind::Exploring);
                    }
                }
            }

            None
        }
        EventType::SessionStart
        | EventType::PermissionRequest
        | EventType::Notification
        | EventType::SubagentStop => None,
    }
}

/// Returns the default localized stage label for implicit phase display (DESIGN.md Section 4.4).
pub fn implicit_stage_label(stage: StageKind) -> &'static str {
    match stage {
        StageKind::Idle => "待命中 (Idle)",
        StageKind::Exploring => "探索代码 (Exploring)",
        StageKind::Planning => "规划方案 (Planning)",
        StageKind::Coding => "编写代码 (Coding)",
        StageKind::Verifying => "测试验证 (Verifying)",
        StageKind::Summarizing => "整理总结 (Summarizing)",
        StageKind::Done => "已完成 (Done)",
        StageKind::ExplicitStep => "执行计划中",
    }
}

fn is_explore_tool(lower: &str) -> bool {
    matches!(
        lower,
        "read"
            | "read_file"
            | "view_file"
            | "view_file_outline"
            | "view_code_item"
            | "glob"
            | "grep"
            | "grep_search"
            | "ripgrep"
            | "find_by_name"
            | "list_dir"
            | "ls"
            | "search"
            | "web_search"
            | "webfetch"
            | "web_fetch"
            | "fetch"
            | "notebookread"
            | "find_files"
            | "search_files"
            | "codebase_search"
    )
}

fn is_edit_tool(lower: &str) -> bool {
    matches!(
        lower,
        "write"
            | "write_file"
            | "write_to_file"
            | "edit"
            | "edit_file"
            | "multiedit"
            | "multi_edit"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "apply_patch"
            | "apply_diff"
            | "notebookedit"
            | "str_replace_editor"
            | "create_file"
            | "delete_file"
            | "patch_file"
    )
}

fn is_verify_tool(lower: &str) -> bool {
    matches!(
        lower,
        "run_tests" | "test" | "tests" | "lint" | "build" | "check" | "browser_subagent" | "verify"
    )
}

fn is_shell_tool(lower: &str) -> bool {
    matches!(
        lower,
        "bash" | "sh" | "shell" | "run_command" | "exec_command" | "terminal" | "command"
    )
}

fn is_plan_document_event(event: &AgentEvent) -> bool {
    let text = format!(
        "{} {}",
        event.summary,
        event
            .payload_json
            .get("path")
            .or_else(|| event.payload_json.get("file_path"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
    )
    .to_ascii_lowercase();
    contains_any(
        &text,
        &["plan.md", "design.md", "implementation_plan.md", "task.md", "rfc.md"],
    )
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{AgentKind, HostApp, IngestChannel, CURRENT_SCHEMA_VERSION};
    use serde_json::json;

    fn make_tool_event(
        id: &str,
        event_type: EventType,
        raw_tool: Option<&str>,
        cmd_sig: Option<&str>,
        summary: &str,
        ts: i64,
    ) -> AgentEvent {
        AgentEvent {
            event_id: id.into(),
            schema_version: CURRENT_SCHEMA_VERSION,
            agent: AgentKind::ClaudeCode,
            host_app: HostApp::Terminal,
            model: Some("claude-sonnet".into()),
            session_id: "sess_1".into(),
            parent_session_id: None,
            turn_id: Some("turn_1".into()),
            cwd: None,
            repo_id: Some("repo/a".into()),
            branch: None,
            source_pid: None,
            event_type,
            timestamp_ms: ts,
            duration_ms: None,
            summary: summary.into(),
            raw_tool: raw_tool.map(str::to_string),
            command_sig: cmd_sig.map(str::to_string),
            plan_items: None,
            payload_json: json!({}),
            ingest_channel: IngestChannel::Hook,
        }
    }

    #[test]
    fn hysteresis_ignores_single_stray_read_during_coding_and_flips_on_two() {
        let mut cls = ImplicitPhaseClassifier::new();

        // Start turn -> Exploring -> Coding
        cls.observe(
            &make_tool_event("e1", EventType::PromptSubmit, None, None, "Add feature", 1_000),
            false,
        );
        assert_eq!(cls.current_stage(), StageKind::Exploring);

        cls.observe(
            &make_tool_event(
                "e2",
                EventType::ToolStart,
                Some("replace_file_content"),
                None,
                "Edit engine.rs",
                2_000,
            ),
            false,
        );
        cls.observe(
            &make_tool_event(
                "e3",
                EventType::ToolEnd,
                Some("replace_file_content"),
                None,
                "Edited engine.rs",
                3_000,
            ),
            false,
        );
        assert_eq!(cls.current_stage(), StageKind::Coding);

        // Single stray Read (ToolStart + ToolEnd) MUST NOT flip Coding -> Exploring
        let t_start = cls.observe(
            &make_tool_event("e4", EventType::ToolStart, Some("Read"), None, "Read types.rs", 4_000),
            false,
        );
        assert_eq!(t_start.current_stage, StageKind::Coding);
        assert!(!t_start.flipped);
        assert_eq!(cls.current_sub_action(), Some("Read types.rs"));

        let t_end = cls.observe(
            &make_tool_event("e5", EventType::ToolEnd, Some("Read"), None, "Read types.rs", 4_500),
            false,
        );
        assert_eq!(t_end.current_stage, StageKind::Coding);
        assert!(!t_end.flipped);

        // A second consecutive Exploring call (Grep) DOES flip Coding -> Exploring
        let t_second = cls.observe(
            &make_tool_event("e6", EventType::ToolStart, Some("Grep"), None, "Grep StageKind", 5_000),
            false,
        );
        assert_eq!(t_second.current_stage, StageKind::Exploring);
        assert!(t_second.flipped);
    }

    #[test]
    fn explicit_plan_tracks_steps_dynamic_additions_and_pace_factor() {
        let mut tracker = PlanTracker::new();
        let initial = vec![
            PlanItem {
                id: "s1".into(),
                label: "调研代码".into(),
                status: PlanItemStatus::InProgress,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(40_000),
                is_added_dynamically: false,
            },
            PlanItem {
                id: "s2".into(),
                label: "编写实现".into(),
                status: PlanItemStatus::Pending,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(60_000),
                is_added_dynamically: false,
            },
        ];

        let d1 = tracker.apply_update(&initial, 10_000, 45_000);
        assert_eq!(d1.newly_added_steps, 0);
        assert_eq!(tracker.active_step_index(), Some(0));
        assert_eq!(tracker.active_step_label().as_deref(), Some("1/2 调研代码"));
        assert!(tracker.pace_factor(45_000).is_none());

        // Complete step 1 in 20s (faster than 40s prior) AND dynamically add step 3!
        let next = vec![
            PlanItem {
                id: "s1".into(),
                label: "调研代码".into(),
                status: PlanItemStatus::Completed,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: None,
                is_added_dynamically: false,
            },
            PlanItem {
                id: "s2".into(),
                label: "编写实现".into(),
                status: PlanItemStatus::InProgress,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: None,
                is_added_dynamically: false,
            },
            PlanItem {
                id: "s3".into(),
                label: "补充边界单测".into(),
                status: PlanItemStatus::Pending,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(45_000),
                is_added_dynamically: false,
            },
        ];

        let d2 = tracker.apply_update(&next, 30_000, 45_000);
        assert_eq!(d2.newly_added_steps, 1);
        assert_eq!(d2.newly_completed_steps.len(), 1);
        assert_eq!(d2.newly_completed_steps[0].1.elapsed_ms, Some(20_000));
        assert!(tracker.items()[2].is_added_dynamically);
        assert_eq!(
            tracker.step_added_annotation().as_deref(),
            Some("计划新增 1 步")
        );
        assert_eq!(tracker.active_step_index(), Some(1));
        assert_eq!(tracker.active_step_label().as_deref(), Some("2/3 编写实现"));

        let pace = tracker.pace_factor(45_000).expect("pace available after step 1");
        // (20_000 + 30_000) / (40_000 + 30_000) = 50/70 = 0.714
        assert!(pace > 0.68 && pace < 0.75, "got {pace}");
    }

    #[test]
    fn active_pending_step_stamps_start_time_and_tracks_elapsed_on_completion() {
        let mut tracker = PlanTracker::new();
        // Plan arrives with all Pending items (no explicit InProgress)
        let pending_only = vec![
            PlanItem {
                id: "p1".into(),
                label: "步骤一".into(),
                status: PlanItemStatus::Pending,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(30_000),
                is_added_dynamically: false,
            },
            PlanItem {
                id: "p2".into(),
                label: "步骤二".into(),
                status: PlanItemStatus::Pending,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(30_000),
                is_added_dynamically: false,
            },
        ];
        tracker.apply_update(&pending_only, 10_000, 30_000);
        assert_eq!(tracker.active_step_index(), Some(0));
        assert_eq!(tracker.items()[0].started_at_ms, Some(10_000));

        // Complete step 1 directly from Pending at t=25_000 -> elapsed_ms must be 15_000!
        let next = vec![
            PlanItem {
                id: "p1".into(),
                label: "步骤一".into(),
                status: PlanItemStatus::Completed,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: None,
                is_added_dynamically: false,
            },
            PlanItem {
                id: "p2".into(),
                label: "步骤二".into(),
                status: PlanItemStatus::Pending,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: None,
                is_added_dynamically: false,
            },
        ];
        let delta = tracker.apply_update(&next, 25_000, 30_000);
        assert_eq!(delta.newly_completed_steps.len(), 1);
        assert_eq!(delta.newly_completed_steps[0].1.elapsed_ms, Some(15_000));
        assert_eq!(tracker.items()[1].started_at_ms, Some(25_000));
        assert!(tracker.pace_factor(30_000).is_some());
    }

    #[test]
    fn incremental_task_create_and_update_preserve_other_tasks_and_labels() {
        let mut tracker = PlanTracker::new();
        assert!(is_incremental_plan_tool(Some("TaskCreate")));
        assert!(is_incremental_plan_tool(Some("TaskUpdate")));
        assert!(!is_incremental_plan_tool(Some("TodoWrite")));

        // TaskCreate #1 and #2
        tracker.apply_incremental_update(
            &[PlanItem {
                id: "task_1".into(),
                label: "实现存储迁移".into(),
                status: PlanItemStatus::Pending,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(40_000),
                is_added_dynamically: false,
            }],
            1_000,
            40_000,
        );
        tracker.apply_incremental_update(
            &[PlanItem {
                id: "task_2".into(),
                label: "补充单元测试".into(),
                status: PlanItemStatus::Pending,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: Some(30_000),
                is_added_dynamically: false,
            }],
            2_000,
            40_000,
        );
        assert_eq!(tracker.total_count(), 2);

        // TaskUpdate on task_1 with placeholder label `"TaskUpdate"` MUST preserve `"实现存储迁移"` AND keep task_2!
        let d = tracker.apply_incremental_update(
            &[PlanItem {
                id: "task_1".into(),
                label: "TaskUpdate".into(),
                status: PlanItemStatus::Completed,
                started_at_ms: None,
                ended_at_ms: None,
                elapsed_ms: None,
                estimated_ms: None,
                is_added_dynamically: false,
            }],
            21_000,
            40_000,
        );
        assert_eq!(tracker.total_count(), 2);
        assert_eq!(tracker.items()[0].label, "实现存储迁移");
        assert_eq!(tracker.items()[0].status, PlanItemStatus::Completed);
        assert_eq!(tracker.items()[0].elapsed_ms, Some(20_000));
        assert_eq!(tracker.items()[1].label, "补充单元测试");
        assert_eq!(tracker.active_step_index(), Some(1));
        assert_eq!(d.newly_completed_steps.len(), 1);
    }
}
