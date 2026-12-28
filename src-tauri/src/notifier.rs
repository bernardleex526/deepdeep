//! Native desktop notification dispatcher honoring DND, quiet hours, per-event toggles,
//! focus suppression, and per-session cooldown (DESIGN.md Section 7.3).

use std::collections::HashMap;

use chrono::{Local, Timelike};
use deepdeep_core::config::NotificationSettings;
use deepdeep_core::types::{AlertKind, HudAlert};
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;
use tracing::debug;

/// Stateful dispatcher gating OS desktop notifications with cooldowns and DND schedules.
#[derive(Debug, Default)]
pub struct NotificationDispatcher {
    last_sent_ms: HashMap<(String, AlertKind), i64>,
}

impl NotificationDispatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Pure policy evaluator returning `true` when `alert` should fire an OS desktop notification,
    /// recording its cooldown timestamp when accepted.
    pub fn should_notify(
        &mut self,
        alert: &HudAlert,
        settings: &NotificationSettings,
        target_app_focused: bool,
        local_hour: u8,
    ) -> bool {
        if !settings.enabled || settings.dnd_enabled {
            return false;
        }
        if settings.skip_when_focused && target_app_focused {
            return false;
        }
        if is_within_quiet_hours(local_hour, settings.dnd_start_hour, settings.dnd_end_hour) {
            return false;
        }

        let event_allowed = match alert.kind {
            AlertKind::Done => settings.on_done,
            AlertKind::WaitingApproval => settings.on_waiting_approval,
            AlertKind::Stalled => settings.on_stalled,
            AlertKind::Retrying => settings.on_retrying,
        };
        if !event_allowed {
            return false;
        }

        let cooldown_ms = (settings.cooldown_secs as i64).saturating_mul(1_000);
        let key = (alert.session_id.clone(), alert.kind);
        if let Some(&prev_ms) = self.last_sent_ms.get(&key) {
            if alert.timestamp_ms.saturating_sub(prev_ms) < cooldown_ms {
                return false;
            }
        }

        self.last_sent_ms
            .retain(|_, at| alert.timestamp_ms.saturating_sub(*at) < cooldown_ms);
        self.last_sent_ms.insert(key, alert.timestamp_ms);
        true
    }

    /// Sends a native OS notification through `tauri-plugin-notification` if permitted by policy.
    pub fn dispatch(
        &mut self,
        app: &AppHandle,
        alert: &HudAlert,
        settings: &NotificationSettings,
        target_app_focused: bool,
    ) -> bool {
        let local_hour = Local::now().hour() as u8;
        if !self.should_notify(alert, settings, target_app_focused, local_hour) {
            return false;
        }

        if let Err(err) = app
            .notification()
            .builder()
            .title(&alert.title)
            .body(&alert.message)
            .show()
        {
            debug!(error = %err, "desktop notification failed to display");
            return false;
        }
        true
    }
}

/// Evaluates whether `local_hour` (`0..=23`) falls inside an optional `[start, end)` quiet window,
/// properly handling overnight wrap-around ranges such as `22..8`.
pub fn is_within_quiet_hours(local_hour: u8, start: Option<u8>, end: Option<u8>) -> bool {
    let (Some(s), Some(e)) = (start, end) else {
        return false;
    };
    let h = local_hour % 24;
    let s = s % 24;
    let e = e % 24;
    if s == e {
        return false;
    }
    if s < e {
        h >= s && h < e
    } else {
        h >= s || h < e
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_alert(kind: AlertKind, ts: i64) -> HudAlert {
        HudAlert {
            alert_id: format!("a-{ts}"),
            session_id: "sess_1".into(),
            kind,
            title: "Notice".into(),
            message: "Body".into(),
            sound: Some("done".into()),
            timestamp_ms: ts,
        }
    }

    #[test]
    fn respects_dnd_quiet_hours_toggles_focus_and_cooldown() {
        let mut dispatcher = NotificationDispatcher::new();
        let mut settings = NotificationSettings::default();

        // Normal alert fires once, suppressed within 60s cooldown, fires again after 60s
        assert!(dispatcher.should_notify(&sample_alert(AlertKind::Done, 100_000), &settings, false, 14));
        assert!(!dispatcher.should_notify(&sample_alert(AlertKind::Done, 130_000), &settings, false, 14));
        assert!(dispatcher.should_notify(&sample_alert(AlertKind::Done, 165_000), &settings, false, 14));

        // Different alert kind on same session is independent
        assert!(dispatcher.should_notify(
            &sample_alert(AlertKind::WaitingApproval, 170_000),
            &settings,
            false,
            14
        ));

        // Focus suppression
        assert!(!dispatcher.should_notify(&sample_alert(AlertKind::Stalled, 175_000), &settings, true, 14));

        // Overnight quiet hours (22:00..08:00)
        settings.dnd_start_hour = Some(22);
        settings.dnd_end_hour = Some(8);
        assert!(!dispatcher.should_notify(&sample_alert(AlertKind::Retrying, 180_000), &settings, false, 23));
        assert!(!dispatcher.should_notify(&sample_alert(AlertKind::Retrying, 181_000), &settings, false, 3));
        assert!(dispatcher.should_notify(&sample_alert(AlertKind::Retrying, 182_000), &settings, false, 10));

        // Manual DND blocks all
        settings.dnd_enabled = true;
        assert!(!dispatcher.should_notify(&sample_alert(AlertKind::Stalled, 300_000), &settings, false, 10));
    }
}
