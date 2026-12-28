//! DeepDeep Tauri v2 desktop runtime orchestrating local archival storage, hybrid collectors,
//! loopback HTTP ingest, adaptive stage FSM + ETA predictor, smart focus scheduler,
//! throttled HUD event pushing, native notifications, system tray, and optional LLM assist.

pub mod hooks_installer;
pub mod http_ingest;
pub mod ipc;
pub mod notifier;
pub mod skin_loader;
pub mod tray;
pub mod window_focus;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use deepdeep_core::collector::{
    run_backfill, BackfillConfig, CollectorConfig, EventReceiver, EventSender, TranscriptWatcher,
};
use deepdeep_core::config::{
    load_or_create_token, AppPaths, AppSettings, ConfigError, SettingsPatch,
};
use deepdeep_core::event::{now_utc_ms, AgentEvent, AnomalyKind, EventType, IngestChannel};
use deepdeep_core::predictor::{LlmAssistClient, StageObservation};
use deepdeep_core::scheduler::{FocusScheduler, HudSnapshotContext};
use deepdeep_core::simulator::Simulator;
use deepdeep_core::state::{PersistenceBatch, StateEngine};
use deepdeep_core::storage::{StageSpanRow, Storage, StorageError};
use deepdeep_core::types::{
    AlertKind, AnalyticsFilter, DemoScenario, HudAlert, HudMode, HudSnapshot, RetrainSummary,
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, Notify};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use crate::http_ingest::{spawn_http_ingest, HttpIngestHandle};
use crate::notifier::NotificationDispatcher;
use crate::skin_loader::SkinLoader;
use crate::window_focus::FocusTarget;

/// Tauri frontend event channel constants (DESIGN.md Section 9.2).
pub const EVENT_HUD_STATE_UPDATED: &str = "hud:state_updated";
pub const EVENT_HUD_ALERT: &str = "hud:alert";
pub const EVENT_BACKFILL_PROGRESS: &str = "backfill:progress";
pub const EVENT_SKIN_CHANGED: &str = "skin:changed";

/// Throttled HUD emission cadence (300ms tick window; urgent transitions pass through immediately).
const HUD_TICK_INTERVAL_MS: u64 = 300;
/// Maximum recent redacted summaries kept per session for optional sparse LLM anomaly diagnosis.
const MAX_RECENT_SUMMARIES: usize = 8;

/// Shared desktop runtime state managed by Tauri.
pub struct AppRuntime {
    pub paths: AppPaths,
    pub bearer_token: String,
    pub skin_loader: SkinLoader,
    pub storage: Mutex<Storage>,
    pub settings: Mutex<AppSettings>,
    pub engine: Mutex<StateEngine>,
    pub scheduler: Mutex<FocusScheduler>,
    pub simulator: Mutex<Option<Simulator>>,
    pub hud_mode: Mutex<HudMode>,
    pub notifier: Mutex<NotificationDispatcher>,
    pub llm_client: Mutex<LlmAssistClient>,
    pub session_pids: Mutex<HashMap<String, u32>>,
    pub recent_summaries: Mutex<HashMap<String, VecDeque<String>>>,
    pub event_tx: EventSender,
    pub active_http_port: AtomicU16,
    pub active_session_count: Arc<AtomicUsize>,
    pub redact_flag: Arc<AtomicBool>,
    pub urgent_notify: Arc<Notify>,
    watcher_guard: Mutex<Option<TranscriptWatcher>>,
    http_ingest_handle: Mutex<Option<HttpIngestHandle>>,
}

impl AppRuntime {
    /// Initializes persistent directories, settings, local `0600` bearer token, WAL SQLite
    /// archive, and hydrates [`EtaPredictor`] from historical spans and command baselines.
    pub fn initialize(paths: AppPaths) -> Result<(Arc<Self>, EventReceiver), String> {
        paths.ensure_dirs().map_err(|e| e.to_string())?;
        let settings =
            AppSettings::load_or_default(&paths.settings_path).map_err(|e| e.to_string())?;
        let bearer_token =
            load_or_create_token(&paths.token_path).map_err(|e| e.to_string())?;

        let mut storage = Storage::open(&paths.db_path).map_err(|e| e.to_string())?;
        storage.set_redact_secrets(settings.privacy.redact_secrets);

        let mut engine = StateEngine::new();
        engine.set_alert_cooldown_ms((settings.notifications.cooldown_secs as i64) * 1_000);
        hydrate_predictor_locked(&storage, &mut engine);

        let llm_client = LlmAssistClient::new(settings.llm_assist.clone())
            .unwrap_or_else(|_| LlmAssistClient::new(Default::default()).expect("default client"));

        let initial_sim = settings
            .demo_mode
            .then(|| Simulator::new(settings.demo_scenario, now_utc_ms()));

        let (event_tx, event_rx) = mpsc::channel(512);
        let redact_flag = Arc::new(AtomicBool::new(settings.privacy.redact_secrets));
        let active_http_port = AtomicU16::new(settings.http_port);
        let skin_loader = SkinLoader::new(&paths.skins_dir);

        let runtime = Arc::new(Self {
            paths,
            bearer_token,
            skin_loader,
            storage: Mutex::new(storage),
            settings: Mutex::new(settings),
            engine: Mutex::new(engine),
            scheduler: Mutex::new(FocusScheduler::new()),
            simulator: Mutex::new(initial_sim),
            hud_mode: Mutex::new(HudMode::Compact),
            notifier: Mutex::new(NotificationDispatcher::new()),
            llm_client: Mutex::new(llm_client),
            session_pids: Mutex::new(HashMap::new()),
            recent_summaries: Mutex::new(HashMap::new()),
            event_tx,
            active_http_port,
            active_session_count: Arc::new(AtomicUsize::new(0)),
            redact_flag,
            urgent_notify: Arc::new(Notify::new()),
            watcher_guard: Mutex::new(None),
            http_ingest_handle: Mutex::new(None),
        });

        Ok((runtime, event_rx))
    }

    pub fn active_http_port(&self) -> u16 {
        self.active_http_port.load(Ordering::Relaxed)
    }

    /// Starts or rebinds the loopback `127.0.0.1` HTTP ingest server on `preferred_port`
    /// (aborting any previously bound server handle first).
    pub async fn start_or_rebind_http_ingest(
        self: &Arc<Self>,
        preferred_port: u16,
    ) -> Result<u16, String> {
        if let Ok(mut guard) = self.http_ingest_handle.lock() {
            if let Some(prev) = guard.take() {
                prev.task.abort();
            }
        }

        let handle = spawn_http_ingest(
            preferred_port,
            self.bearer_token.clone(),
            self.event_tx.clone(),
            Arc::clone(&self.redact_flag),
            Arc::clone(&self.active_session_count),
        )
        .await
        .map_err(|e| e.to_string())?;

        let bound_port = handle.addr.port();
        self.active_http_port.store(bound_port, Ordering::Relaxed);
        if let Ok(mut guard) = self.http_ingest_handle.lock() {
            *guard = Some(handle);
        }
        Ok(bound_port)
    }

    pub fn settings_snapshot(&self) -> AppSettings {
        self.settings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn update_settings(&self, patch: SettingsPatch) -> Result<AppSettings, ConfigError> {
        let (prev_demo_mode, prev_demo_scenario, updated) = {
            let mut settings = self.settings.lock().unwrap_or_else(|p| p.into_inner());
            let prev_mode = settings.demo_mode;
            let prev_sc = settings.demo_scenario;
            settings.apply_patch(patch);
            settings.save(&self.paths.settings_path)?;
            (prev_mode, prev_sc, settings.clone())
        };

        self.redact_flag
            .store(updated.privacy.redact_secrets, Ordering::Relaxed);
        if let Ok(mut storage) = self.storage.lock() {
            storage.set_redact_secrets(updated.privacy.redact_secrets);
        }
        if let Ok(mut engine) = self.engine.lock() {
            engine.set_alert_cooldown_ms((updated.notifications.cooldown_secs as i64) * 1_000);
        }
        if let Ok(client) = LlmAssistClient::new(updated.llm_assist.clone()) {
            if let Ok(mut guard) = self.llm_client.lock() {
                *guard = client;
            }
        }

        // Sync live simulator state whenever `demo_mode` or `demo_scenario` changed via Settings.
        if updated.demo_mode != prev_demo_mode || updated.demo_scenario != prev_demo_scenario {
            self.sync_simulator_state(updated.demo_mode, updated.demo_scenario);
        }

        self.urgent_notify.notify_one();
        Ok(updated)
    }

    fn sync_simulator_state(&self, enabled: bool, scenario: DemoScenario) {
        if let Ok(mut engine) = self.engine.lock() {
            engine.clear_demo_sessions();
        }
        if let Ok(mut sim_guard) = self.simulator.lock() {
            if enabled {
                *sim_guard = Some(Simulator::new(scenario, now_utc_ms()));
            } else {
                *sim_guard = None;
            }
        }
    }

    pub fn pin_session(&self, session_id: Option<String>) {
        if let Ok(mut sched) = self.scheduler.lock() {
            sched.pin_session(session_id);
        }
        self.urgent_notify.notify_one();
    }

    pub fn dismiss_session(&self, session_id: String) {
        if let Ok(mut sched) = self.scheduler.lock() {
            sched.dismiss_session(session_id);
        }
        self.urgent_notify.notify_one();
    }

    pub fn set_hud_mode(&self, mode: HudMode) {
        if let Ok(mut guard) = self.hud_mode.lock() {
            *guard = mode;
        }
        self.urgent_notify.notify_one();
    }

    pub fn set_demo_mode(&self, enabled: bool, scenario: Option<DemoScenario>) {
        let target_scenario = {
            let mut settings = self.settings.lock().unwrap_or_else(|p| p.into_inner());
            settings.demo_mode = enabled;
            if let Some(sc) = scenario {
                settings.demo_scenario = sc;
            }
            let _ = settings.save(&self.paths.settings_path);
            settings.demo_scenario
        };

        self.sync_simulator_state(enabled, target_scenario);
        self.urgent_notify.notify_one();
    }

    /// Advances the active simulator to `now_ms`. When a scenario finishes and loops for a new
    /// cycle, clears prior demo session state first so deterministic `sim_*` `event_id`s are
    /// accepted cleanly by [`StateEngine`].
    pub fn advance_simulator(&self, now_ms: i64) -> Vec<AgentEvent> {
        let mut reset_occurred = false;
        let events = {
            let mut sim_guard = self.simulator.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(sim) = sim_guard.as_mut() {
                if sim.is_finished()
                    && now_ms.saturating_sub(sim.start_time_ms())
                        > sim.total_duration_ms().saturating_add(18_000)
                {
                    let sc = sim.scenario();
                    sim.reset(sc, now_ms);
                    reset_occurred = true;
                }
                sim.advance(now_ms)
            } else {
                Vec::new()
            }
        };

        if reset_occurred {
            if let Ok(mut engine) = self.engine.lock() {
                engine.clear_demo_sessions();
            }
        }
        events
    }

    pub fn toggle_dnd(&self, app: &AppHandle) {
        let next_dnd = !self.settings_snapshot().notifications.dnd_enabled;
        let _ = self.update_settings(SettingsPatch {
            notifications: Some(deepdeep_core::config::NotificationSettingsPatch {
                dnd_enabled: Some(next_dnd),
                ..Default::default()
            }),
            ..Default::default()
        });
        self.emit_snapshot_now(app);
    }

    pub fn toggle_demo_mode(&self, app: &AppHandle) {
        let snap = self.settings_snapshot();
        self.set_demo_mode(!snap.demo_mode, Some(snap.demo_scenario));
        self.emit_snapshot_now(app);
    }

    pub fn focus_target_for_session(&self, session_id: &str) -> Option<FocusTarget> {
        let view = {
            let engine = self.engine.lock().unwrap_or_else(|p| p.into_inner());
            engine.get_session(session_id).cloned()?
        };
        let pid = self
            .session_pids
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(session_id)
            .copied();
        Some(FocusTarget::from_session(&view, pid))
    }

    pub fn build_snapshot(&self) -> HudSnapshot {
        let now_ms = now_utc_ms();
        let settings = self.settings_snapshot();
        let hud_mode = *self.hud_mode.lock().unwrap_or_else(|p| p.into_inner());
        let ctx = HudSnapshotContext {
            demo_mode: settings.demo_mode,
            demo_scenario: settings.demo_mode.then_some(settings.demo_scenario),
            dnd_enabled: settings.notifications.dnd_enabled,
            muted: settings.notifications.muted,
            active_skin_id: settings.hud.active_skin_id,
            hud_mode,
        };

        let sessions = {
            let engine = self.engine.lock().unwrap_or_else(|p| p.into_inner());
            engine.active_sessions().to_vec()
        };

        let snapshot = {
            let mut scheduler = self.scheduler.lock().unwrap_or_else(|p| p.into_inner());
            scheduler.build_hud_snapshot(&sessions, now_ms, &ctx)
        };

        self.active_session_count
            .store(snapshot.active_count as usize, Ordering::Relaxed);
        snapshot
    }

    pub fn emit_snapshot_now(&self, app: &AppHandle) {
        let snapshot = self.build_snapshot();
        let _ = app.emit(EVENT_HUD_STATE_UPDATED, &snapshot);
    }

    pub fn rehydrate_predictor_from_storage(&self) -> Result<(), StorageError> {
        let storage = self.storage.lock().unwrap_or_else(|p| p.into_inner());
        let mut engine = self.engine.lock().unwrap_or_else(|p| p.into_inner());
        hydrate_predictor_locked(&storage, &mut engine);
        Ok(())
    }

    pub fn retrain_and_rehydrate(&self) -> Result<RetrainSummary, StorageError> {
        let summary = {
            let mut storage = self.storage.lock().unwrap_or_else(|p| p.into_inner());
            storage.retrain_baseline()?
        };
        self.rehydrate_predictor_from_storage()?;
        Ok(summary)
    }

    /// Processes a batch of ingested events: persists non-simulator events to SQLite, feeds
    /// `StateEngine`, drains completed persistence artifacts, triggers optional sparse LLM assist,
    /// and dispatches alerts & urgent HUD updates.
    fn process_events(self: &Arc<Self>, app: &AppHandle, events: Vec<AgentEvent>) {
        if events.is_empty() {
            return;
        }

        let (alerts, urgent, llm_opening_prompts) = self.ingest_and_persist_batch(events);

        // Emit alerts & native OS notifications + optional sparse LLM diagnosis (never for demos).
        self.handle_alerts(app, alerts);

        // Optional sparse LLM opening complexity classification (strictly off by default).
        for (sid, prompt, ts) in llm_opening_prompts {
            self.maybe_spawn_llm_opening(app, sid, prompt, ts);
        }

        if urgent {
            self.emit_snapshot_now(app);
        }
    }

    /// Core headless ingestion + persistence step shared by live runtime and unit tests.
    pub fn ingest_and_persist_batch(
        &self,
        events: Vec<AgentEvent>,
    ) -> (Vec<HudAlert>, bool, Vec<(String, String, i64)>) {
        let mut real_events_for_db = Vec::new();
        let mut alerts = Vec::new();
        let mut urgent = false;
        let mut llm_opening_prompts: Vec<(String, String, i64)> = Vec::new();

        for ev in events {
            if let Some(pid) = ev.source_pid {
                if let Ok(mut pids) = self.session_pids.lock() {
                    pids.insert(ev.session_id.clone(), pid);
                }
            }
            if !ev.summary.trim().is_empty() {
                if let Ok(mut map) = self.recent_summaries.lock() {
                    let q = map.entry(ev.session_id.clone()).or_default();
                    if q.len() >= MAX_RECENT_SUMMARIES {
                        q.pop_front();
                    }
                    q.push_back(ev.summary.clone());
                }
            }

            if matches!(
                ev.event_type,
                EventType::PermissionRequest | EventType::TurnStop | EventType::SessionEnd
            ) {
                urgent = true;
            }

            if ev.event_type == EventType::PromptSubmit
                && ev.ingest_channel != IngestChannel::Simulator
                && !ev.summary.trim().is_empty()
            {
                llm_opening_prompts.push((
                    ev.session_id.clone(),
                    ev.summary.clone(),
                    ev.timestamp_ms,
                ));
            }

            if ev.ingest_channel != IngestChannel::Simulator {
                real_events_for_db.push(ev.clone());
            }

            let ev_alerts = {
                let mut engine = self.engine.lock().unwrap_or_else(|p| p.into_inner());
                engine.ingest(ev)
            };
            if !ev_alerts.is_empty() {
                urgent = true;
                alerts.extend(ev_alerts);
            }
        }

        let batch = {
            let mut engine = self.engine.lock().unwrap_or_else(|p| p.into_inner());
            engine.drain_persistence_batch()
        };
        self.persist_to_storage(&real_events_for_db, batch);

        (alerts, urgent, llm_opening_prompts)
    }

    pub fn persist_to_storage(&self, real_events: &[AgentEvent], batch: PersistenceBatch) {
        if real_events.is_empty() && batch.is_empty() {
            return;
        }
        let Ok(mut storage) = self.storage.lock() else {
            return;
        };

        // Track `(session_id, command_sig, timestamp_ms)` entries that `insert_events_batch`
        // will already record into `command_stats` so `batch.command_runs` never double-counts them.
        let mut recorded_by_event_insert: HashSet<(String, String, i64)> = HashSet::new();
        for ev in real_events {
            if ev.ingest_channel != IngestChannel::Simulator
                && matches!(ev.event_type, EventType::ToolEnd | EventType::ToolFail)
            {
                if let (Some(sig), Some(_dur)) = (ev.command_sig.as_deref(), ev.duration_ms) {
                    recorded_by_event_insert.insert((
                        ev.session_id.clone(),
                        sig.to_string(),
                        ev.timestamp_ms,
                    ));
                }
            }
        }

        if !real_events.is_empty() {
            if let Err(err) = storage.insert_events_batch(real_events) {
                warn!(error = %err, "failed to persist ingested events batch");
            }
        }

        let mut upserted_turn_ids: HashSet<String> = HashSet::new();
        for turn in &batch.completed_turns {
            if let Err(err) = storage.upsert_turn(turn) {
                warn!(error = %err, turn_id = %turn.turn_id, "failed to upsert completed turn");
            } else {
                upserted_turn_ids.insert(turn.turn_id.clone());
            }
        }

        for obs in &batch.enriched_spans {
            // Ensure parent `turns` row exists for intermediate spans emitted before TurnStop
            // so `stage_spans.turn_id REFERENCES turns(turn_id)` never fails with FK error.
            if !upserted_turn_ids.contains(&obs.span.turn_id) {
                if let Err(err) = storage.conn().execute(
                    "INSERT OR IGNORE INTO turns (
                        turn_id, session_id, turn_index, archetype, complexity_factor,
                        plan_mode, retry_rounds, started_at_ms
                     ) VALUES (?1, ?2, 0, ?3, 1.0, 'implicit', ?4, ?5)",
                    (
                        &obs.span.turn_id,
                        &obs.span.session_id,
                        obs.archetype.as_str(),
                        obs.span.retry_round as i64,
                        obs.span.started_at_ms,
                    ),
                ) {
                    warn!(
                        error = %err,
                        turn_id = %obs.span.turn_id,
                        "failed to ensure parent turn row for intermediate stage span"
                    );
                } else {
                    upserted_turn_ids.insert(obs.span.turn_id.clone());
                }
            }

            let row = StageSpanRow {
                span_id: None,
                turn_id: obs.span.turn_id.clone(),
                session_id: obs.span.session_id.clone(),
                repo_id: obs.repo_id.clone(),
                agent: obs.agent.clone(),
                model: obs.model.clone(),
                archetype: obs.archetype,
                stage_kind: obs.span.stage_kind,
                stage_label: obs.span.stage_label.clone(),
                step_index: obs.span.step_index,
                retry_round: obs.span.retry_round,
                started_at_ms: obs.span.started_at_ms,
                ended_at_ms: obs.span.ended_at_ms,
                duration_ms: obs.span.duration_ms,
                tool_count: obs.span.tool_count,
                fail_count: obs.span.fail_count,
            };
            if let Err(err) = storage.insert_stage_span(&row) {
                warn!(error = %err, turn_id = %row.turn_id, "failed to persist stage span");
            }
        }

        for snap in &batch.prediction_snapshots {
            if let Err(err) = storage.insert_prediction_snapshot(snap) {
                warn!(error = %err, "failed to persist prediction snapshot");
            }
        }

        for cmd in &batch.command_runs {
            let key = (
                cmd.session_id.clone(),
                cmd.command_sig.clone(),
                cmd.completed_at_ms,
            );
            if recorded_by_event_insert.contains(&key) {
                continue;
            }
            if let Err(err) = storage.record_command_sample(
                cmd.repo_id.as_deref(),
                &cmd.command_sig,
                cmd.duration_ms,
                cmd.succeeded,
                cmd.completed_at_ms,
            ) {
                warn!(error = %err, command_sig = %cmd.command_sig, "failed to record command stat sample");
            }
        }
    }

    fn handle_alerts(self: &Arc<Self>, app: &AppHandle, alerts: Vec<HudAlert>) {
        if alerts.is_empty() {
            return;
        }
        let notif_settings = self.settings_snapshot().notifications;
        for alert in alerts {
            let _ = app.emit(EVENT_HUD_ALERT, &alert);

            if let Ok(mut dispatcher) = self.notifier.lock() {
                dispatcher.dispatch(app, &alert, &notif_settings, false);
            }

            if matches!(alert.kind, AlertKind::Stalled | AlertKind::Retrying) {
                let is_demo = self
                    .engine
                    .lock()
                    .ok()
                    .and_then(|e| e.get_session(&alert.session_id).map(|v| v.is_demo))
                    .unwrap_or(false);
                if is_demo {
                    continue;
                }
                let anomaly = if alert.kind == AlertKind::Stalled {
                    AnomalyKind::Stalled
                } else {
                    AnomalyKind::Retrying
                };
                self.maybe_spawn_llm_diagnosis(app, alert.session_id, anomaly, alert.timestamp_ms);
            }
        }
    }

    fn maybe_spawn_llm_opening(
        self: &Arc<Self>,
        app: &AppHandle,
        session_id: String,
        prompt_summary: String,
        now_ms: i64,
    ) {
        let client = self
            .llm_client
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if !client.can_invoke_for_session(&session_id, now_ms) {
            return;
        }
        let runtime = Arc::clone(self);
        let app_handle = app.clone();
        tokio::spawn(async move {
            if let Some(res) = client
                .classify_opening_turn(&session_id, &prompt_summary, now_ms)
                .await
            {
                if let Ok(mut engine) = runtime.engine.lock() {
                    engine.apply_llm_complexity(
                        &session_id,
                        Some(res.archetype),
                        res.complexity_factor,
                        now_utc_ms(),
                    );
                }
                runtime.emit_snapshot_now(&app_handle);
            }
        });
    }

    fn maybe_spawn_llm_diagnosis(
        self: &Arc<Self>,
        app: &AppHandle,
        session_id: String,
        anomaly: AnomalyKind,
        now_ms: i64,
    ) {
        let client = self
            .llm_client
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if !client.can_invoke_for_session(&session_id, now_ms) {
            return;
        }
        let retry_round = self
            .engine
            .lock()
            .ok()
            .and_then(|e| e.get_session(&session_id).map(|v| v.retry_round))
            .unwrap_or(0);
        let summaries: Vec<String> = self
            .recent_summaries
            .lock()
            .ok()
            .and_then(|m| m.get(&session_id).map(|q| q.iter().cloned().collect()))
            .unwrap_or_default();

        let runtime = Arc::clone(self);
        let app_handle = app.clone();
        tokio::spawn(async move {
            if let Some(res) = client
                .diagnose_anomaly(&session_id, anomaly, retry_round, &summaries, now_ms)
                .await
            {
                if let Ok(mut engine) = runtime.engine.lock() {
                    engine.apply_llm_diagnostic(&session_id, res.diagnosis_zh);
                }
                runtime.emit_snapshot_now(&app_handle);
            }
        });
    }
}

fn hydrate_predictor_locked(storage: &Storage, engine: &mut StateEngine) {
    let spans = storage
        .list_stage_spans(&AnalyticsFilter::default())
        .unwrap_or_default();
    let stage_obs: Vec<StageObservation> = spans
        .into_iter()
        .filter_map(|row| {
            let dur = row.duration_ms?;
            Some(StageObservation {
                repo_id: row.repo_id,
                agent: row.agent,
                model: row.model,
                archetype: row.archetype,
                stage_kind: row.stage_kind,
                duration_ms: dur,
                observed_at_ms: row.ended_at_ms.unwrap_or(row.started_at_ms),
                retry_round: row.retry_round,
            })
        })
        .collect();
    let cmd_stats = storage.list_command_stats(None).unwrap_or_default();
    let predictor = engine.predictor_mut();
    predictor.load_from_enriched_records(&stage_obs, &cmd_stats);

    if let Ok(report) = storage.get_analytics(&AnalyticsFilter::default()) {
        if report.overall_p80_coverage > 0.0 {
            predictor.recalibrate_from_p80_coverage(report.overall_p80_coverage);
        }
    }
}

fn start_background_services(
    app: &AppHandle,
    runtime: Arc<AppRuntime>,
    mut event_rx: EventReceiver,
) {
    // 1. Start passive transcript watcher across discovered Claude / Codex / Antigravity dirs.
    let backfill_defaults = BackfillConfig::discover_default();
    let mut watch_roots = Vec::new();
    watch_roots.extend(backfill_defaults.claude_roots.iter().cloned());
    watch_roots.extend(backfill_defaults.codex_roots.iter().cloned());
    watch_roots.extend(backfill_defaults.antigravity_roots.iter().cloned());

    let settings = runtime.settings_snapshot();
    match TranscriptWatcher::start(
        CollectorConfig {
            watch_roots,
            backfill_days: settings.privacy.backfill_days,
            backfill_max_sessions: settings.privacy.backfill_max_sessions,
            redact_secrets: settings.privacy.redact_secrets,
        },
        runtime.event_tx.clone(),
    ) {
        Ok(watcher) => {
            if let Ok(mut guard) = runtime.watcher_guard.lock() {
                *guard = Some(watcher);
            }
        }
        Err(err) => {
            warn!(error = %err, "failed to start passive transcript watcher");
        }
    }

    // 2. Start loopback 127.0.0.1 HTTP ingest server (retaining handle for live port rebinding).
    let rt_http = Arc::clone(&runtime);
    tauri::async_runtime::spawn(async move {
        let preferred_port = rt_http.active_http_port();
        match rt_http.start_or_rebind_http_ingest(preferred_port).await {
            Ok(bound_port) => {
                if bound_port != preferred_port {
                    let _ = rt_http.update_settings(SettingsPatch {
                        http_port: Some(bound_port),
                        ..Default::default()
                    });
                }
            }
            Err(err) => {
                warn!(error = %err, "failed to launch loopback HTTP ingest server");
            }
        }
    });

    // 3. Low-priority Day-1 cold-start backfill task using its OWN WAL SQLite connection so it
    //    never blocks the 300ms HUD loop or dashboard IPC queries.
    let rt_backfill = Arc::clone(&runtime);
    let app_backfill = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let snap = rt_backfill.settings_snapshot();
        let mut cfg = BackfillConfig::discover_default();
        cfg.max_age_days = snap.privacy.backfill_days;
        cfg.max_sessions = snap.privacy.backfill_max_sessions;
        cfg.redact_secrets = snap.privacy.redact_secrets;

        let mut dedicated_storage = match Storage::open(&rt_backfill.paths.db_path) {
            Ok(mut s) => {
                s.set_redact_secrets(snap.privacy.redact_secrets);
                s
            }
            Err(err) => {
                warn!(error = %err, "failed to open dedicated backfill SQLite connection");
                return;
            }
        };

        let res = run_backfill(&cfg, &mut dedicated_storage, |progress| {
            let _ = app_backfill.emit(EVENT_BACKFILL_PROGRESS, &progress);
        });

        match res {
            Ok(done) => {
                info!(
                    scanned = done.scanned_files,
                    imported = done.imported_sessions,
                    "cold-start backfill complete"
                );
                let _ = rt_backfill.rehydrate_predictor_from_storage();
            }
            Err(err) => {
                warn!(error = %err, "cold-start backfill failed");
            }
        }
    });

    // 4. Main event loop & 300ms throttled HUD tick loop.
    let rt_loop = Arc::clone(&runtime);
    let app_loop = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(HUD_TICK_INTERVAL_MS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut dirty = false;

        loop {
            tokio::select! {
                maybe_ev = event_rx.recv() => {
                    let Some(first) = maybe_ev else {
                        break;
                    };
                    let mut batch = vec![first];
                    while let Ok(next) = event_rx.try_recv() {
                        batch.push(next);
                        if batch.len() >= 64 {
                            break;
                        }
                    }
                    rt_loop.process_events(&app_loop, batch);
                    dirty = true;
                }
                _ = rt_loop.urgent_notify.notified() => {
                    rt_loop.emit_snapshot_now(&app_loop);
                    dirty = false;
                }
                _ = tick.tick() => {
                    let now_ms = now_utc_ms();

                    // Advance demo simulator if enabled (zero DB pollution, clean cycle resets).
                    let sim_events = rt_loop.advance_simulator(now_ms);
                    if !sim_events.is_empty() {
                        rt_loop.process_events(&app_loop, sim_events);
                        dirty = true;
                    }

                    // Advance StateEngine timers (stalls, celebration decay, live ETA progression).
                    let (tick_alerts, has_active, persist_batch) = {
                        let mut engine = rt_loop.engine.lock().unwrap_or_else(|p| p.into_inner());
                        let alerts = engine.tick(now_ms);
                        let has_active = !engine.active_sessions().is_empty();
                        let batch = engine.drain_persistence_batch();
                        (alerts, has_active, batch)
                    };

                    rt_loop.persist_to_storage(&[], persist_batch);
                    if !tick_alerts.is_empty() {
                        rt_loop.handle_alerts(&app_loop, tick_alerts);
                        dirty = true;
                    }

                    if dirty || has_active {
                        rt_loop.emit_snapshot_now(&app_loop);
                        dirty = false;
                    }
                }
            }
        }
    });
}

/// Entrypoint launching the DeepDeep Tauri v2 desktop application.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .try_init();

    let paths = AppPaths::resolve().unwrap_or_else(|_| AppPaths::from_data_dir(".deepdeep-data"));
    let (runtime, event_rx) =
        AppRuntime::initialize(paths).expect("failed to initialize DeepDeep core runtime");

    let setup_runtime = Arc::clone(&runtime);
    let event_rx_cell = Mutex::new(Some(event_rx));

    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(runtime)
        .setup(move |app| {
            let handle = app.handle();

            // Explicitly allow `<AppPaths::skins_dir>` recursively in Tauri's asset protocol
            // so custom skin images & SFX load cleanly across macOS, Windows, and Linux.
            if let Err(err) = app
                .asset_protocol_scope()
                .allow_directory(&setup_runtime.paths.skins_dir, true)
            {
                warn!(
                    path = %setup_runtime.paths.skins_dir.display(),
                    error = %err,
                    "failed to register skins directory in asset protocol scope"
                );
            }

            tray::setup_tray(handle, Arc::clone(&setup_runtime))?;

            let shortcut = setup_runtime.settings_snapshot().hud.global_shortcut;
            if let Err(err) = tray::register_global_shortcut(handle, &shortcut) {
                warn!(shortcut = %shortcut, error = %err, "initial global shortcut registration failed");
            }

            if let Some(hud_win) = app.get_webview_window("hud") {
                ipc::clamp_window_to_monitor(&hud_win);
            }

            if let Some(rx) = event_rx_cell.lock().ok().and_then(|mut g| g.take()) {
                start_background_services(handle, Arc::clone(&setup_runtime), rx);
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ipc::get_hud_snapshot,
            ipc::pin_session,
            ipc::dismiss_session,
            ipc::focus_session_window,
            ipc::set_hud_mode,
            ipc::get_analytics,
            ipc::list_history_sessions,
            ipc::get_session_trace,
            ipc::retrain_baseline,
            ipc::install_hooks,
            ipc::uninstall_hooks,
            ipc::list_skins,
            ipc::import_skin_pack,
            ipc::set_active_skin,
            ipc::get_settings,
            ipc::update_settings,
            ipc::export_archive,
            ipc::import_archive,
            ipc::set_demo_mode,
            ipc::open_dashboard_window,
        ])
        .run(tauri::generate_context!())
        .expect("error while running DeepDeep desktop application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use deepdeep_core::event::{AgentKind, HostApp, CURRENT_SCHEMA_VERSION};
    use deepdeep_core::types::{HistoryQuery, HudMode};
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn runtime_initializes_toggles_demo_and_keeps_sqlite_clean_of_simulator_events() {
        let dir = tempdir().unwrap();
        let paths = AppPaths::from_data_dir(dir.path());
        let (runtime, _rx) = AppRuntime::initialize(paths).unwrap();

        let snap0 = runtime.build_snapshot();
        assert_eq!(snap0.active_skin_id, "default-whale");
        assert_eq!(snap0.active_count, 0);
        assert!(!snap0.demo_mode);

        // Enable OrcaParallel demo mode via update_settings (verifies demo_mode sync too!)
        runtime
            .update_settings(SettingsPatch {
                demo_mode: Some(true),
                demo_scenario: Some(DemoScenario::OrcaParallel),
                ..Default::default()
            })
            .unwrap();

        let start = now_utc_ms();
        let sim_events = runtime.advance_simulator(start + 15_000);
        assert!(!sim_events.is_empty());
        runtime.ingest_and_persist_batch(sim_events);

        let snap1 = runtime.build_snapshot();
        assert!(snap1.demo_mode);
        assert!(snap1.active_count >= 1);

        let first_id = snap1.sessions[0].session_id.clone();
        runtime.pin_session(Some(first_id.clone()));
        assert_eq!(
            runtime.build_snapshot().pinned_session_id.as_deref(),
            Some(first_id.as_str())
        );

        runtime.set_hud_mode(HudMode::Queue);
        assert_eq!(runtime.build_snapshot().hud_mode, HudMode::Queue);

        runtime.dismiss_session(first_id.clone());
        assert!(runtime
            .build_snapshot()
            .sessions
            .iter()
            .all(|s| s.session_id != first_id));

        // Real SQLite archive must still have zero sessions (zero simulator pollution!)
        let history = runtime
            .storage
            .lock()
            .unwrap()
            .list_history_sessions(&HistoryQuery::default())
            .unwrap();
        assert_eq!(history.total, 0);

        let retrain = runtime.retrain_and_rehydrate().unwrap();
        assert_eq!(retrain.sessions_processed, 0);
    }

    #[test]
    fn simulator_loop_reset_clears_demo_sessions_so_cycle_two_does_not_freeze() {
        let dir = tempdir().unwrap();
        let paths = AppPaths::from_data_dir(dir.path());
        let (runtime, _rx) = AppRuntime::initialize(paths).unwrap();

        runtime.set_demo_mode(true, Some(DemoScenario::SingleSmooth));
        let (start_ms, total_ms) = {
            let guard = runtime.simulator.lock().unwrap();
            let sim = guard.as_ref().unwrap();
            (sim.start_time_ms(), sim.total_duration_ms())
        };

        // Drain full cycle 1
        let cycle1_events = runtime.advance_simulator(start_ms + total_ms + 1_000);
        assert!(!cycle1_events.is_empty());
        runtime.ingest_and_persist_batch(cycle1_events);

        // Advance past celebration dwell (+18s) -> triggers reset + clear_demo_sessions()
        let cycle2_start = start_ms + total_ms + 25_000;
        let cycle2_head = runtime.advance_simulator(cycle2_start);
        assert!(!cycle2_head.is_empty());
        runtime.ingest_and_persist_batch(cycle2_head);

        let cycle2_mid = runtime.advance_simulator(cycle2_start + 15_000);
        assert!(!cycle2_mid.is_empty());
        runtime.ingest_and_persist_batch(cycle2_mid);

        let snap = runtime.build_snapshot();
        assert!(
            snap.active_count >= 1,
            "cycle 2 demo events must not be dropped by seen_event_id_set"
        );
    }

    #[test]
    fn live_persistence_saves_intermediate_spans_without_fk_errors_and_avoids_command_double_count()
    {
        let dir = tempdir().unwrap();
        let paths = AppPaths::from_data_dir(dir.path());
        let (runtime, _rx) = AppRuntime::initialize(paths).unwrap();
        let base = now_utc_ms() - 60_000;

        let make_ev = |id: &str,
                       et: EventType,
                       ts: i64,
                       tool: Option<&str>,
                       cmd: Option<&str>,
                       dur: Option<u64>| AgentEvent {
            event_id: id.into(),
            schema_version: CURRENT_SCHEMA_VERSION,
            agent: AgentKind::ClaudeCode,
            host_app: HostApp::Terminal,
            model: Some("claude-sonnet".into()),
            session_id: "sess_live_fk".into(),
            parent_session_id: None,
            turn_id: Some("turn_live_1".into()),
            cwd: Some("/workspace/repo".into()),
            repo_id: Some("owner/repo".into()),
            branch: Some("main".into()),
            source_pid: None,
            event_type: et,
            timestamp_ms: ts,
            duration_ms: dur,
            summary: format!("{id} summary"),
            raw_tool: tool.map(str::to_string),
            command_sig: cmd.map(str::to_string),
            plan_items: None,
            payload_json: json!({}),
            ingest_channel: IngestChannel::Hook,
        };

        // 1. PromptSubmit + Exploring -> Coding transition WHILE turn is still active (no TurnStop yet!)
        runtime.ingest_and_persist_batch(vec![
            make_ev("e1", EventType::PromptSubmit, base, None, None, None),
            make_ev("e2", EventType::ToolStart, base + 1_000, Some("Read"), None, None),
            make_ev("e3", EventType::ToolEnd, base + 4_000, Some("Read"), None, Some(3_000)),
            make_ev("e4", EventType::ToolStart, base + 5_000, Some("Edit"), None, None),
            make_ev("e5", EventType::ToolStart, base + 7_000, Some("Edit"), None, None),
        ]);

        // Intermediate Exploring stage span must ALREADY be persisted without FK error!
        let spans_mid = runtime
            .storage
            .lock()
            .unwrap()
            .list_stage_spans(&AnalyticsFilter::default())
            .unwrap();
        assert!(
            !spans_mid.is_empty(),
            "intermediate stage span must persist before TurnStop without FK failure"
        );

        // 2. Run two commands:
        //    (a) explicit duration_ms = Some(12_000) -> recorded by insert_events_batch ONLY (count = 1, not 2!)
        //    (b) missing duration_ms = None -> inferred by StateEngine and recorded via batch.command_runs (count = 1)
        runtime.ingest_and_persist_batch(vec![
            make_ev(
                "c1_s",
                EventType::ToolStart,
                base + 10_000,
                Some("Bash"),
                Some("cargo test"),
                None,
            ),
            make_ev(
                "c1_e",
                EventType::ToolEnd,
                base + 22_000,
                Some("Bash"),
                Some("cargo test"),
                Some(12_000),
            ),
            make_ev(
                "c2_s",
                EventType::ToolStart,
                base + 25_000,
                Some("Bash"),
                Some("pnpm build"),
                None,
            ),
            make_ev(
                "c2_e",
                EventType::ToolEnd,
                base + 33_000,
                Some("Bash"),
                Some("pnpm build"),
                None,
            ),
            make_ev("t_end", EventType::TurnStop, base + 35_000, None, None, Some(35_000)),
        ]);

        let stats = runtime
            .storage
            .lock()
            .unwrap()
            .list_command_stats(Some("owner/repo"))
            .unwrap();
        let cargo_stat = stats
            .iter()
            .find(|s| s.command_sig == "cargo test")
            .expect("cargo test stat");
        assert_eq!(
            cargo_stat.sample_count, 1,
            "explicit-duration command must not be double-counted"
        );
        let pnpm_stat = stats
            .iter()
            .find(|s| s.command_sig == "pnpm build")
            .expect("pnpm build stat");
        assert_eq!(
            pnpm_stat.sample_count, 1,
            "inferred-duration command must still be recorded once"
        );
        assert_eq!(pnpm_stat.p50_ms, Some(8_000));
    }
}
