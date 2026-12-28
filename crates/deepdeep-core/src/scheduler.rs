//! Smart focus multi-session scheduler with exact priority scoring, manual pin/dismiss
//! controls, 5-second anti-thrash dwell guard, and [`HudSnapshot`] assembly
//! (DESIGN.md Section 7.2).

use std::collections::HashSet;

use crate::config::DEFAULT_SKIN_ID;
use crate::event::{AnomalyKind, ConfidenceLevel, StageKind};
use crate::types::{
    DemoScenario, HudMode, HudSnapshot, MascotState, SessionProgressView, SessionStatus,
};

/// Base priority scores from DESIGN.md Section 7.2.
pub const SCORE_WAITING_APPROVAL: i32 = 100;
pub const SCORE_STALLED: i32 = 85;
pub const SCORE_RETRYING: i32 = 75;
pub const SCORE_FINISHING_SOON: i32 = 65;
pub const SCORE_RUNNING: i32 = 50;
pub const SCORE_RECENTLY_DONE: i32 = 30;
pub const SCORE_IDLE: i32 = 0;

/// Minimum dwell duration before switching between equal-priority `Running` sessions (5 seconds).
pub const MIN_DWELL_MS: i64 = 5_000;

/// Remaining ETA threshold below which a non-low-confidence running session becomes `FinishingSoon`.
pub const FINISHING_SOON_THRESHOLD_MS: u64 = 20_000;

/// UI/runtime metadata combined with scheduled sessions when assembling a [`HudSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudSnapshotContext {
    pub demo_mode: bool,
    pub demo_scenario: Option<DemoScenario>,
    pub dnd_enabled: bool,
    pub muted: bool,
    pub active_skin_id: String,
    pub hud_mode: HudMode,
}

impl Default for HudSnapshotContext {
    fn default() -> Self {
        Self {
            demo_mode: false,
            demo_scenario: None,
            dnd_enabled: false,
            muted: false,
            active_skin_id: DEFAULT_SKIN_ID.to_string(),
            hud_mode: HudMode::Compact,
        }
    }
}

/// Computes the exact DESIGN.md Section 7.2 focus priority score for one session:
///
/// `WaitingApproval (100) > Stalled (85) > Retrying (75) > FinishingSoon (<20s, non-low confidence, 65)
///  > Running (50) > RecentlyDone (30) > Idle (0)`
pub fn compute_priority_score(session: &SessionProgressView) -> i32 {
    if session.status == SessionStatus::Archived
        || session.stage_progress.stage_kind == StageKind::Idle
    {
        return SCORE_IDLE;
    }

    if session.status == SessionStatus::Done
        || session.stage_progress.stage_kind == StageKind::Done
    {
        return SCORE_RECENTLY_DONE;
    }

    match session.anomaly {
        Some(AnomalyKind::WaitingApproval) => return SCORE_WAITING_APPROVAL,
        Some(AnomalyKind::Stalled) => return SCORE_STALLED,
        Some(AnomalyKind::Retrying) => return SCORE_RETRYING,
        None => {}
    }

    // FinishingSoon: predicted `eta_p50_ms < 20s` and confidence is not `Low`.
    let effective_eta_ms = if session.turn_progress.eta_p50_ms > 0 {
        session.turn_progress.eta_p50_ms
    } else {
        session.stage_progress.eta_p50_ms
    };
    if session.confidence != ConfidenceLevel::Low
        && effective_eta_ms > 0
        && effective_eta_ms < FINISHING_SOON_THRESHOLD_MS
    {
        return SCORE_FINISHING_SOON;
    }

    SCORE_RUNNING
}

/// Schedules which active session occupies the primary HUD focus capsule while preventing
/// rapid visual thrashing between equal-priority running sessions.
#[derive(Debug, Default)]
pub struct FocusScheduler {
    pinned_session_id: Option<String>,
    dismissed_sessions: HashSet<String>,
    current_focus_id: Option<String>,
    last_switch_ms: i64,
}

impl FocusScheduler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Pins (or unpins when `None`) a specific session to the focus capsule.
    pub fn pin(&mut self, session_id: Option<String>) {
        self.pinned_session_id = session_id;
    }

    /// Alias for [`Self::pin`] matching the `pin_session` IPC command name.
    pub fn pin_session(&mut self, session_id: Option<String>) {
        self.pin(session_id);
    }

    /// Returns the currently pinned session ID, if any.
    pub fn pinned_session_id(&self) -> Option<&str> {
        self.pinned_session_id.as_deref()
    }

    /// Returns the currently focused session ID from the most recent selection pass.
    pub fn current_focus_id(&self) -> Option<&str> {
        self.current_focus_id.as_deref()
    }

    /// Hides a session from the active HUD view without affecting background archival.
    pub fn dismiss(&mut self, session_id: String) {
        if self.pinned_session_id.as_deref() == Some(session_id.as_str()) {
            self.pinned_session_id = None;
        }
        if self.current_focus_id.as_deref() == Some(session_id.as_str()) {
            self.current_focus_id = None;
        }
        self.dismissed_sessions.insert(session_id);
    }

    /// Alias for [`Self::dismiss`] matching the `dismiss_session` IPC command name.
    pub fn dismiss_session(&mut self, session_id: String) {
        self.dismiss(session_id);
    }

    /// Restores a previously dismissed session to the HUD view.
    pub fn undismiss(&mut self, session_id: &str) {
        self.dismissed_sessions.remove(session_id);
    }

    /// Returns whether a session has been dismissed from the HUD view.
    pub fn is_dismissed(&self, session_id: &str) -> bool {
        self.dismissed_sessions.contains(session_id)
    }

    /// Recomputes priority scores on all sessions, enforces pin override and 5-second
    /// anti-thrash dwell guard, and returns the selected focus `session_id`.
    pub fn select_focus(
        &mut self,
        sessions: &mut [SessionProgressView],
        now_ms: i64,
    ) -> Option<String> {
        for session in sessions.iter_mut() {
            session.priority_score = compute_priority_score(session);
            session.is_pinned =
                self.pinned_session_id.as_deref() == Some(session.session_id.as_str());
        }

        // Manual pin override (if visible and non-idle).
        if let Some(pinned) = &self.pinned_session_id {
            if let Some(s) = sessions.iter().find(|s| {
                &s.session_id == pinned
                    && !self.dismissed_sessions.contains(&s.session_id)
                    && s.priority_score > SCORE_IDLE
            }) {
                if self.current_focus_id.as_deref() != Some(s.session_id.as_str()) {
                    self.current_focus_id = Some(s.session_id.clone());
                    self.last_switch_ms = now_ms;
                }
                return self.current_focus_id.clone();
            }
        }

        // Select best non-dismissed, non-idle candidate by `(priority_score, last_event_at_ms)` desc.
        let best = sessions
            .iter()
            .filter(|s| {
                !self.dismissed_sessions.contains(&s.session_id) && s.priority_score > SCORE_IDLE
            })
            .max_by(|a, b| {
                a.priority_score
                    .cmp(&b.priority_score)
                    .then_with(|| a.last_event_at_ms.cmp(&b.last_event_at_ms))
                    .then_with(|| b.session_id.cmp(&a.session_id))
            });

        let Some(best_session) = best else {
            self.current_focus_id = None;
            return None;
        };

        // Apply 5-second anti-thrash dwell guard when switching between equal-priority sessions,
        // while allowing strictly higher-priority states (e.g. WaitingApproval/Stalled/Retrying/
        // FinishingSoon) to preempt immediately!
        if let Some(ref current_id) = self.current_focus_id {
            if current_id != &best_session.session_id {
                if let Some(current_session) = sessions.iter().find(|s| {
                    &s.session_id == current_id
                        && !self.dismissed_sessions.contains(&s.session_id)
                        && s.priority_score > SCORE_IDLE
                }) {
                    let equal_priority = best_session.priority_score == current_session.priority_score;
                    let within_dwell = now_ms.saturating_sub(self.last_switch_ms) < MIN_DWELL_MS;
                    if equal_priority && within_dwell {
                        return Some(current_id.clone());
                    }
                }
            }
        }

        let chosen = best_session.session_id.clone();
        if self.current_focus_id.as_deref() != Some(chosen.as_str()) {
            self.current_focus_id = Some(chosen.clone());
            self.last_switch_ms = now_ms;
        }
        Some(chosen)
    }

    /// Produces a complete, sorted [`HudSnapshot`] ready for `get_hud_snapshot` and
    /// `hud:state_updated` IPC pushes.
    pub fn build_hud_snapshot(
        &mut self,
        sessions: &[SessionProgressView],
        now_ms: i64,
        ctx: &HudSnapshotContext,
    ) -> HudSnapshot {
        let mut visible: Vec<SessionProgressView> = sessions
            .iter()
            .filter(|s| !self.dismissed_sessions.contains(&s.session_id))
            .cloned()
            .collect();

        let focus_session_id = self.select_focus(&mut visible, now_ms);

        // Exclude completely idle/archived sessions from the active HUD queue.
        visible.retain(|s| s.priority_score > SCORE_IDLE);

        // Sort queue: focused session first, then priority_score desc, then last_event_at_ms desc.
        visible.sort_by(|a, b| {
            let a_focus = focus_session_id.as_deref() == Some(a.session_id.as_str());
            let b_focus = focus_session_id.as_deref() == Some(b.session_id.as_str());
            b_focus
                .cmp(&a_focus)
                .then_with(|| b.is_pinned.cmp(&a.is_pinned))
                .then_with(|| b.priority_score.cmp(&a.priority_score))
                .then_with(|| b.last_event_at_ms.cmp(&a.last_event_at_ms))
                .then_with(|| a.session_id.cmp(&b.session_id))
        });

        let mascot_state = focus_session_id
            .as_deref()
            .and_then(|fid| visible.iter().find(|s| s.session_id == fid))
            .map(|s| s.mascot_state)
            .unwrap_or(MascotState::IdleSleep);

        let active_count = visible.len() as u32;
        let pinned_session_id = self
            .pinned_session_id
            .as_ref()
            .filter(|pid| visible.iter().any(|s| &s.session_id == *pid))
            .cloned();

        HudSnapshot {
            timestamp_ms: now_ms,
            focus_session_id,
            pinned_session_id,
            mascot_state,
            sessions: visible,
            active_count,
            demo_mode: ctx.demo_mode,
            demo_scenario: ctx.demo_scenario,
            dnd_enabled: ctx.dnd_enabled,
            muted: ctx.muted,
            active_skin_id: ctx.active_skin_id.clone(),
            hud_mode: ctx.hud_mode,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{AgentKind, HostApp, TaskArchetype};
    use crate::types::{BucketLevel, StageMode, StageProgressView, TurnProgressView};

    fn mock_session(
        id: &str,
        stage: StageKind,
        status: SessionStatus,
        anomaly: Option<AnomalyKind>,
        turn_eta_ms: u64,
        confidence: ConfidenceLevel,
        last_event_at_ms: i64,
    ) -> SessionProgressView {
        SessionProgressView {
            session_id: id.into(),
            parent_session_id: None,
            agent: AgentKind::ClaudeCode,
            host_app: HostApp::Orca,
            model: Some("claude-sonnet".into()),
            repo_id: Some("repo/a".into()),
            repo_name: Some("a".into()),
            cwd: None,
            branch: Some(format!("feat/{id}")),
            title: format!("Task {id}"),
            status,
            archetype: TaskArchetype::Feature,
            anomaly,
            retry_round: if anomaly == Some(AnomalyKind::Retrying) {
                2
            } else {
                0
            },
            mascot_state: MascotState::from_stage_and_anomaly(stage, anomaly),
            priority_score: 0,
            is_pinned: false,
            is_demo: false,
            active_tool: None,
            active_command: None,
            stage_progress: StageProgressView {
                mode: StageMode::ImplicitPhase,
                stage_kind: stage,
                label: "stage".into(),
                step_index: None,
                total_steps: None,
                elapsed_ms: 10_000,
                progress_pct: 50.0,
                eta_p50_ms: turn_eta_ms,
                eta_p80_ms: turn_eta_ms * 2,
                eta_low_ms: turn_eta_ms / 2,
                eta_high_ms: turn_eta_ms * 2,
                baseline_p50_ms: None,
                baseline_p80_ms: None,
                is_overrun: false,
                overrun_ms: 0,
            },
            turn_progress: TurnProgressView {
                completed_units: 1,
                estimated_total_units: 4,
                elapsed_ms: 20_000,
                progress_pct: 50.0,
                eta_p50_ms: turn_eta_ms,
                eta_p80_ms: turn_eta_ms * 2,
                eta_low_ms: turn_eta_ms / 2,
                eta_high_ms: turn_eta_ms * 2,
                pace_factor: None,
            },
            plan_items: vec![],
            confidence,
            bucket_level: BucketLevel::L1,
            sample_count: 20,
            reason_text: String::new(),
            llm_diagnostic: None,
            similar_sessions: vec![],
            started_at_ms: 0,
            last_event_at_ms,
            subagent_count: 0,
        }
    }

    #[test]
    fn exact_priority_score_ordering_matches_design_spec() {
        let approval = mock_session(
            "a",
            StageKind::Coding,
            SessionStatus::Waiting,
            Some(AnomalyKind::WaitingApproval),
            40_000,
            ConfidenceLevel::High,
            100,
        );
        let stalled = mock_session(
            "b",
            StageKind::Coding,
            SessionStatus::Stalled,
            Some(AnomalyKind::Stalled),
            40_000,
            ConfidenceLevel::Low,
            100,
        );
        let retrying = mock_session(
            "c",
            StageKind::Verifying,
            SessionStatus::Running,
            Some(AnomalyKind::Retrying),
            40_000,
            ConfidenceLevel::Low,
            100,
        );
        let finishing_soon = mock_session(
            "d",
            StageKind::Summarizing,
            SessionStatus::Running,
            None,
            12_000,
            ConfidenceLevel::Medium,
            100,
        );
        let finishing_low_conf = mock_session(
            "e",
            StageKind::Summarizing,
            SessionStatus::Running,
            None,
            12_000,
            ConfidenceLevel::Low,
            100,
        );
        let running = mock_session(
            "f",
            StageKind::Coding,
            SessionStatus::Running,
            None,
            45_000,
            ConfidenceLevel::High,
            100,
        );
        let done = mock_session(
            "g",
            StageKind::Done,
            SessionStatus::Done,
            None,
            0,
            ConfidenceLevel::High,
            100,
        );
        let idle = mock_session(
            "h",
            StageKind::Idle,
            SessionStatus::Archived,
            None,
            0,
            ConfidenceLevel::Low,
            100,
        );

        assert_eq!(compute_priority_score(&approval), SCORE_WAITING_APPROVAL);
        assert_eq!(compute_priority_score(&stalled), SCORE_STALLED);
        assert_eq!(compute_priority_score(&retrying), SCORE_RETRYING);
        assert_eq!(compute_priority_score(&finishing_soon), SCORE_FINISHING_SOON);
        assert_eq!(compute_priority_score(&finishing_low_conf), SCORE_RUNNING);
        assert_eq!(compute_priority_score(&running), SCORE_RUNNING);
        assert_eq!(compute_priority_score(&done), SCORE_RECENTLY_DONE);
        assert_eq!(compute_priority_score(&idle), SCORE_IDLE);
    }

    #[test]
    fn anti_thrash_5s_dwell_and_immediate_anomaly_preemption() {
        let mut sched = FocusScheduler::new();

        let mut sessions = vec![
            mock_session(
                "s1",
                StageKind::Coding,
                SessionStatus::Running,
                None,
                40_000,
                ConfidenceLevel::High,
                10_000,
            ),
            mock_session(
                "s2",
                StageKind::Coding,
                SessionStatus::Running,
                None,
                40_000,
                ConfidenceLevel::High,
                9_000,
            ),
        ];

        // At t=10s, s1 is focused
        assert_eq!(sched.select_focus(&mut sessions, 10_000).as_deref(), Some("s1"));

        // At t=12s (2s dwell < 5s), s2 gets newer event -> anti-thrash keeps s1!
        sessions[1].last_event_at_ms = 12_000;
        assert_eq!(sched.select_focus(&mut sessions, 12_000).as_deref(), Some("s1"));

        // At t=13s (3s dwell < 5s), s2 enters WaitingApproval -> IMMEDIATELY preempts s1!
        sessions[1].anomaly = Some(AnomalyKind::WaitingApproval);
        sessions[1].status = SessionStatus::Waiting;
        assert_eq!(sched.select_focus(&mut sessions, 13_000).as_deref(), Some("s2"));

        // Clear s2's approval; at t=14s s1 has newer event, still within 5s of s2 switch at 13s -> keeps s2
        sessions[1].anomaly = None;
        sessions[1].status = SessionStatus::Running;
        sessions[0].last_event_at_ms = 14_000;
        assert_eq!(sched.select_focus(&mut sessions, 14_000).as_deref(), Some("s2"));

        // At t=18_500ms (>= 5s after switch at 13s) -> switches cleanly to s1!
        assert_eq!(sched.select_focus(&mut sessions, 18_500).as_deref(), Some("s1"));
    }

    #[test]
    fn pin_override_dismiss_and_hud_snapshot_assembly() {
        let mut sched = FocusScheduler::new();
        let sessions = vec![
            mock_session(
                "s1",
                StageKind::Coding,
                SessionStatus::Running,
                None,
                45_000,
                ConfidenceLevel::High,
                10_000,
            ),
            mock_session(
                "s2",
                StageKind::Verifying,
                SessionStatus::Waiting,
                Some(AnomalyKind::WaitingApproval),
                30_000,
                ConfidenceLevel::High,
                11_000,
            ),
        ];

        // Manual pin forces s1 even though s2 is WaitingApproval
        sched.pin_session(Some("s1".into()));
        let snap1 = sched.build_hud_snapshot(&sessions, 12_000, &HudSnapshotContext::default());
        assert_eq!(snap1.focus_session_id.as_deref(), Some("s1"));
        assert_eq!(snap1.pinned_session_id.as_deref(), Some("s1"));
        assert_eq!(snap1.sessions[0].session_id, "s1");
        assert!(snap1.sessions[0].is_pinned);
        assert_eq!(snap1.active_count, 2);

        // Dismiss s1 -> clears pin and falls back immediately to s2
        sched.dismiss_session("s1".into());
        let snap2 = sched.build_hud_snapshot(&sessions, 12_500, &HudSnapshotContext::default());
        assert_eq!(snap2.focus_session_id.as_deref(), Some("s2"));
        assert_eq!(snap2.pinned_session_id, None);
        assert_eq!(snap2.mascot_state, MascotState::WaitingApproval);
        assert_eq!(snap2.active_count, 1);
        assert_eq!(snap2.sessions.len(), 1);

        // Undismiss restores s1
        sched.undismiss("s1");
        assert!(!sched.is_dismissed("s1"));
    }
}
