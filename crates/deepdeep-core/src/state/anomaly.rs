//! Orthogonal anomaly detection (`WaitingApproval`, `Retrying`, `Stalled`) layered above
//! the underlying development stage without losing stage state (DESIGN.md Section 4.2).

use crate::event::{AgentEvent, AnomalyKind, EventType, StageKind};

/// Default silence threshold in milliseconds for `Exploring`, `Coding`, `Verifying`, `Summarizing`.
pub const DEFAULT_STALL_THRESHOLD_MS: i64 = 60_000;

/// Relaxed silence threshold in milliseconds for `Planning` (and high-thinking reasoning stages).
pub const PLANNING_STALL_THRESHOLD_MS: i64 = 120_000;

/// Multiplier applied to known running command historical P80 before triggering `Stalled`.
pub const COMMAND_P80_STALL_MULTIPLIER: f64 = 1.8;

/// Transitions triggered by a single event or time tick inside [`AnomalyTracker`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnomalyTransitions {
    pub entered_waiting_approval: bool,
    pub cleared_waiting_approval: bool,
    pub entered_retrying: bool,
    pub retry_round_incremented: bool,
    pub cleared_retrying: bool,
    pub entered_stalled: bool,
    pub cleared_stalled: bool,
}

/// Tracks the three orthogonal anomaly dimensions (`WaitingApproval`, `Retrying`, `Stalled`)
/// independently so the underlying stage is never overwritten.
#[derive(Debug, Clone, Default)]
pub struct AnomalyTracker {
    waiting_approval: bool,
    retrying: bool,
    stalled: bool,
    retry_round: u32,
    consecutive_tool_failures: u32,
    verify_fail_count: u32,
    entered_retry_via_verify: bool,
    last_verify_failed: bool,
    last_stall_threshold_ms: i64,
}

impl AnomalyTracker {
    pub fn new() -> Self {
        Self {
            last_stall_threshold_ms: DEFAULT_STALL_THRESHOLD_MS,
            ..Self::default()
        }
    }

    /// Resets per-turn retry and approval counters when starting a fresh turn.
    pub fn reset_for_new_turn(&mut self) {
        self.waiting_approval = false;
        self.retrying = false;
        self.stalled = false;
        self.retry_round = 0;
        self.consecutive_tool_failures = 0;
        self.verify_fail_count = 0;
        self.entered_retry_via_verify = false;
        self.last_verify_failed = false;
    }

    /// Returns the highest-urgency active anomaly overlay (`WaitingApproval > Stalled > Retrying`).
    pub fn active_anomaly(&self) -> Option<AnomalyKind> {
        if self.waiting_approval {
            Some(AnomalyKind::WaitingApproval)
        } else if self.stalled {
            Some(AnomalyKind::Stalled)
        } else if self.retrying {
            Some(AnomalyKind::Retrying)
        } else {
            None
        }
    }

    pub fn is_waiting_approval(&self) -> bool {
        self.waiting_approval
    }

    pub fn is_retrying(&self) -> bool {
        self.retrying
    }

    pub fn is_stalled(&self) -> bool {
        self.stalled
    }

    pub fn retry_round(&self) -> u32 {
        self.retry_round
    }

    pub fn last_verify_failed(&self) -> bool {
        self.last_verify_failed
    }

    pub fn last_stall_threshold_ms(&self) -> i64 {
        self.last_stall_threshold_ms
    }

    /// Updates anomaly states from an incoming canonical [`AgentEvent`].
    pub fn on_event(
        &mut self,
        event: &AgentEvent,
        current_stage: StageKind,
        is_verifying_context: bool,
    ) -> AnomalyTransitions {
        let mut tr = AnomalyTransitions::default();

        // Any new event automatically clears `Stalled`.
        if self.stalled {
            self.stalled = false;
            tr.cleared_stalled = true;
        }

        // Handle approval request / approval notification triggers.
        if is_approval_trigger(event) {
            if !self.waiting_approval {
                self.waiting_approval = true;
                tr.entered_waiting_approval = true;
            }
            return tr;
        }

        // Clear `WaitingApproval` upon any subsequent progress event.
        if self.waiting_approval && is_approval_clearing_event(event.event_type) {
            self.waiting_approval = false;
            tr.cleared_waiting_approval = true;
        }

        match event.event_type {
            EventType::ToolFail => {
                self.consecutive_tool_failures = self.consecutive_tool_failures.saturating_add(1);
                let prev_round = self.retry_round;
                let was_retrying = self.retrying;

                if is_verifying_context || current_stage == StageKind::Verifying {
                    self.last_verify_failed = true;
                    self.verify_fail_count = self.verify_fail_count.saturating_add(1);
                    if self.verify_fail_count >= 2 {
                        self.retrying = true;
                        self.entered_retry_via_verify = true;
                        self.retry_round = self.retry_round.max(self.verify_fail_count - 1);
                    }
                }

                if self.consecutive_tool_failures >= 2 {
                    self.retrying = true;
                    self.retry_round = self.retry_round.max(self.consecutive_tool_failures - 1);
                }

                if self.retrying && !was_retrying {
                    tr.entered_retrying = true;
                }
                if self.retry_round > prev_round {
                    tr.retry_round_incremented = true;
                }
            }
            EventType::ToolEnd => {
                self.consecutive_tool_failures = 0;

                if is_verifying_context || current_stage == StageKind::Verifying {
                    // A passing verification clears the retry loop completely.
                    self.last_verify_failed = false;
                    self.verify_fail_count = 0;
                    self.entered_retry_via_verify = false;
                    if self.retrying {
                        self.retrying = false;
                        tr.cleared_retrying = true;
                    }
                } else if self.retrying && !self.entered_retry_via_verify {
                    // If retrying was caused purely by non-verify consecutive tool failures,
                    // a successful tool call resolves it.
                    self.retrying = false;
                    tr.cleared_retrying = true;
                }
            }
            EventType::TurnStop | EventType::SessionEnd => {
                if self.retrying {
                    self.retrying = false;
                    tr.cleared_retrying = true;
                }
                self.consecutive_tool_failures = 0;
                self.verify_fail_count = 0;
                self.entered_retry_via_verify = false;
                self.last_verify_failed = false;
            }
            _ => {}
        }

        tr
    }

    /// Explicitly clears `Stalled` (e.g. when child subagent progress arrives for a parent session).
    pub fn clear_stalled(&mut self) -> bool {
        if self.stalled {
            self.stalled = false;
            true
        } else {
            false
        }
    }

    /// Evaluates the dynamic silence threshold at `now_ms`, transitioning into `Stalled` if
    /// the session is active, not awaiting human approval, and silent past the threshold,
    /// and clearing `Stalled` if fresh activity brought silence back within threshold.
    pub fn on_tick(
        &mut self,
        now_ms: i64,
        last_event_at_ms: i64,
        current_stage: StageKind,
        model: Option<&str>,
        running_command_p80_ms: Option<u64>,
    ) -> AnomalyTransitions {
        let mut tr = AnomalyTransitions::default();

        if !current_stage.is_active() || self.waiting_approval {
            if self.stalled {
                self.stalled = false;
                tr.cleared_stalled = true;
            }
            return tr;
        }

        let threshold = compute_stall_threshold_ms(current_stage, model, running_command_p80_ms);
        self.last_stall_threshold_ms = threshold;

        let silence_ms = now_ms.saturating_sub(last_event_at_ms);
        if silence_ms > threshold {
            if !self.stalled {
                self.stalled = true;
                tr.entered_stalled = true;
            }
        } else if self.stalled {
            self.stalled = false;
            tr.cleared_stalled = true;
        }

        tr
    }
}

/// Computes the dynamic silence threshold in milliseconds (DESIGN.md Section 4.2):
/// - `60s` default for `Exploring` / `Coding` / `Verifying` / `Summarizing` / `ExplicitStep`.
/// - `120s` in `Planning` (or for high-thinking reasoning models in `Planning`).
/// - `max(default, command_p80 * 1.8)` whenever a known command is currently executing.
pub fn compute_stall_threshold_ms(
    stage: StageKind,
    model: Option<&str>,
    running_command_p80_ms: Option<u64>,
) -> i64 {
    let base = match stage {
        StageKind::Planning => PLANNING_STALL_THRESHOLD_MS,
        StageKind::Exploring if is_high_thinking_model(model) => DEFAULT_STALL_THRESHOLD_MS + 15_000,
        _ => DEFAULT_STALL_THRESHOLD_MS,
    };

    if let Some(p80) = running_command_p80_ms.filter(|&v| v > 0) {
        let cmd_threshold = ((p80 as f64) * COMMAND_P80_STALL_MULTIPLIER).round() as i64;
        base.max(cmd_threshold)
    } else {
        base
    }
}

fn is_high_thinking_model(model: Option<&str>) -> bool {
    model.is_some_and(|m| {
        let l = m.to_ascii_lowercase();
        l.contains("o1")
            || l.contains("o3")
            || l.contains("r1")
            || l.contains("opus")
            || l.contains("thinking")
            || l.contains("pro")
    })
}

/// Returns `true` if `event` signals that the agent is waiting on user approval or input.
pub fn is_approval_trigger(event: &AgentEvent) -> bool {
    if event.event_type == EventType::PermissionRequest {
        return true;
    }
    if event.event_type == EventType::Notification {
        let kind_hint = event
            .payload_json
            .get("notification_type")
            .or_else(|| event.payload_json.get("type"))
            .or_else(|| event.payload_json.get("kind"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if kind_hint.contains("permission")
            || kind_hint.contains("approval")
            || kind_hint.contains("elicitation")
            || kind_hint.contains("confirm")
        {
            return true;
        }

        let lower = event.summary.to_ascii_lowercase();
        return lower.contains("approval")
            || lower.contains("permission")
            || lower.contains("confirm")
            || lower.contains("awaiting input")
            || lower.contains("审批")
            || lower.contains("授权")
            || lower.contains("等待确认");
    }
    false
}

fn is_approval_clearing_event(event_type: EventType) -> bool {
    matches!(
        event_type,
        EventType::ToolStart
            | EventType::ToolEnd
            | EventType::ToolFail
            | EventType::PromptSubmit
            | EventType::PlanUpdate
            | EventType::AssistantText
            | EventType::TurnStop
            | EventType::SessionEnd
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{AgentKind, HostApp, IngestChannel, CURRENT_SCHEMA_VERSION};
    use serde_json::json;

    fn make_event(event_type: EventType, summary: &str, ts: i64) -> AgentEvent {
        AgentEvent {
            event_id: format!("e_{ts}"),
            schema_version: CURRENT_SCHEMA_VERSION,
            agent: AgentKind::ClaudeCode,
            host_app: HostApp::Terminal,
            model: Some("claude-sonnet".into()),
            session_id: "s1".into(),
            parent_session_id: None,
            turn_id: Some("t1".into()),
            cwd: None,
            repo_id: None,
            branch: None,
            source_pid: None,
            event_type,
            timestamp_ms: ts,
            duration_ms: None,
            summary: summary.into(),
            raw_tool: Some("Bash".into()),
            command_sig: Some("pytest".into()),
            plan_items: None,
            payload_json: json!({}),
            ingest_channel: IngestChannel::Hook,
        }
    }

    #[test]
    fn approval_triggers_and_clears_orthogonally() {
        let mut tracker = AnomalyTracker::new();
        let tr1 = tracker.on_event(
            &make_event(EventType::PermissionRequest, "Allow running rm -rf?", 1_000),
            StageKind::Coding,
            false,
        );
        assert!(tr1.entered_waiting_approval);
        assert_eq!(tracker.active_anomaly(), Some(AnomalyKind::WaitingApproval));

        // Next progress event clears WaitingApproval immediately
        let tr2 = tracker.on_event(
            &make_event(EventType::ToolStart, "Running command", 2_000),
            StageKind::Coding,
            false,
        );
        assert!(tr2.cleared_waiting_approval);
        assert_eq!(tracker.active_anomaly(), None);
    }

    #[test]
    fn retry_loop_triggers_on_consecutive_fails_and_verify_code_verify_cycles() {
        let mut tracker = AnomalyTracker::new();

        // Fail 1 in Verifying -> not yet Retrying
        let t1 = tracker.on_event(
            &make_event(EventType::ToolFail, "pytest failed", 1_000),
            StageKind::Verifying,
            true,
        );
        assert!(!t1.entered_retrying);
        assert_eq!(tracker.retry_round(), 0);

        // Agent edits code (Coding ToolEnd)
        tracker.on_event(
            &make_event(EventType::ToolEnd, "Edited auth.py", 2_000),
            StageKind::Coding,
            false,
        );

        // Fail 2 in Verifying -> enters Retrying round 1
        let t2 = tracker.on_event(
            &make_event(EventType::ToolFail, "pytest failed again", 3_000),
            StageKind::Verifying,
            true,
        );
        assert!(t2.entered_retrying);
        assert_eq!(tracker.retry_round(), 1);
        assert_eq!(tracker.active_anomaly(), Some(AnomalyKind::Retrying));

        // Another edit + Fail 3 -> retry_round = 2
        tracker.on_event(
            &make_event(EventType::ToolEnd, "Edited auth.py", 4_000),
            StageKind::Coding,
            false,
        );
        let t3 = tracker.on_event(
            &make_event(EventType::ToolFail, "pytest failed 3rd time", 5_000),
            StageKind::Verifying,
            true,
        );
        assert!(t3.retry_round_incremented);
        assert_eq!(tracker.retry_round(), 2);

        // Passing verification clears Retrying
        let t4 = tracker.on_event(
            &make_event(EventType::ToolEnd, "pytest passed", 6_000),
            StageKind::Verifying,
            true,
        );
        assert!(t4.cleared_retrying);
        assert_eq!(tracker.active_anomaly(), None);
    }

    #[test]
    fn dynamic_stall_thresholds_respect_stage_and_command_p80() {
        let mut tracker = AnomalyTracker::new();

        // Coding: 60s threshold
        assert_eq!(
            compute_stall_threshold_ms(StageKind::Coding, None, None),
            60_000
        );
        // Planning: 120s threshold
        assert_eq!(
            compute_stall_threshold_ms(StageKind::Planning, None, None),
            120_000
        );
        // Running command with P80 = 100s -> max(60s, 180s) = 180s
        assert_eq!(
            compute_stall_threshold_ms(StageKind::Verifying, None, Some(100_000)),
            180_000
        );

        // At +55s in Coding -> not stalled
        let t1 = tracker.on_tick(55_000, 0, StageKind::Coding, None, None);
        assert!(!t1.entered_stalled);
        assert!(!tracker.is_stalled());

        // At +65s in Coding -> stalled!
        let t2 = tracker.on_tick(65_000, 0, StageKind::Coding, None, None);
        assert!(t2.entered_stalled);
        assert_eq!(tracker.active_anomaly(), Some(AnomalyKind::Stalled));

        // New event auto-clears Stalled
        let t3 = tracker.on_event(
            &make_event(EventType::ToolStart, "Resume work", 70_000),
            StageKind::Coding,
            false,
        );
        assert!(t3.cleared_stalled);
        assert_eq!(tracker.active_anomaly(), None);
    }
}
