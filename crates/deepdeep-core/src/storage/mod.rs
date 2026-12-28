//! Local SQLite (WAL) archival storage, schema migrations, and analytics query layer
//! matching DESIGN.md Section 6.2 (`sessions`, `turns`, `stage_spans`, `events`,
//! `command_stats`, `prediction_snapshots`, and `backfill_cursors`).

pub mod migrations;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::{TimeZone, Utc};
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tracing::debug;
use uuid::Uuid;

use crate::event::{
    now_utc_ms, AgentEvent, AgentKind, ConfidenceLevel, EventType, HostApp, IngestChannel,
    PlanItem, StageKind, TaskArchetype,
};
use crate::predictor::{EtaPredictor, StageObservation};
use crate::types::{
    AccuracyPoint, AnalyticsFilter, AnalyticsReport, ArchiveOpResult, BucketLevel,
    CommandLeaderboardItem, EventRecord, HistoryQuery, PagedSessions, PredictionSnapshotRecord,
    RetrainSummary, SessionStatus, SessionSummary, SessionTrace, StageBreakdownItem,
    StageSpanRecord, TurnRecord,
};

/// Sentinel `repo_id` used for cross-repository fallback entries in `command_stats`.
pub const GLOBAL_REPO_ID: &str = "__global__";
/// Maximum rolling sample window kept per `(repo_id, command_sig)`.
const MAX_COMMAND_SAMPLES: usize = 200;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("record not found: {0}")]
    NotFound(String),
    #[error("invalid archive database: {0}")]
    InvalidArchive(String),
}

/// Cursor tracking incremental cold-start backfill progress per transcript file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BackfillCursor {
    pub file_path: String,
    pub inode: Option<u64>,
    pub file_size: u64,
    pub mtime_ms: i64,
    pub byte_offset: u64,
    pub last_scanned_at_ms: i64,
}

/// Persisted command duration statistics row (`command_stats`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CommandStatRecord {
    pub repo_id: String,
    pub command_sig: String,
    pub sample_count: u64,
    pub success_count: u64,
    pub p50_ms: Option<u64>,
    pub p80_ms: Option<u64>,
    pub mean_log_ms: Option<f64>,
    pub std_log_ms: Option<f64>,
    pub recent_samples_ms: Vec<u64>,
    pub updated_at_ms: i64,
}

/// Upsert payload for the `sessions` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SessionUpsert {
    pub session_id: String,
    pub parent_session_id: Option<String>,
    pub agent: AgentKind,
    pub host_app: HostApp,
    pub model: Option<String>,
    pub repo_id: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub title: Option<String>,
    pub source_path: Option<String>,
    pub source_pid: Option<u32>,
    pub status: SessionStatus,
    pub started_at_ms: i64,
    pub last_event_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub is_backfilled: bool,
}

/// Full persisted row in `stage_spans` (including bucketing metadata used by `EtaPredictor`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct StageSpanRow {
    pub span_id: Option<i64>,
    pub turn_id: String,
    pub session_id: String,
    pub repo_id: Option<String>,
    pub agent: AgentKind,
    pub model: Option<String>,
    pub archetype: TaskArchetype,
    pub stage_kind: StageKind,
    pub stage_label: String,
    pub step_index: Option<u32>,
    pub retry_round: u32,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub duration_ms: Option<u64>,
    pub tool_count: u32,
    pub fail_count: u32,
}

/// Handle to the local SQLite archival database.
#[derive(Debug)]
pub struct Storage {
    conn: Connection,
    db_path: Option<PathBuf>,
    redact_secrets: bool,
}

impl Storage {
    /// Opens or initializes a WAL-mode SQLite database at `path`.
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        migrations::run_migrations(&conn)?;
        debug!(path = %path.display(), "opened deepdeep SQLite archive");
        Ok(Self {
            conn,
            db_path: Some(path.to_path_buf()),
            redact_secrets: true,
        })
    }

    /// Opens an ephemeral in-memory SQLite database for tests.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        migrations::run_migrations(&conn)?;
        Ok(Self {
            conn,
            db_path: None,
            redact_secrets: true,
        })
    }

    /// Enables or disables automatic secret redaction prior to persistence (enabled by default).
    pub fn set_redact_secrets(&mut self, enabled: bool) {
        self.redact_secrets = enabled;
    }

    /// Returns whether automatic secret redaction is enabled on this handle.
    pub fn redact_secrets(&self) -> bool {
        self.redact_secrets
    }

    /// Returns the filesystem path of the database, or `None` if in-memory.
    pub fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    /// Returns a shared reference to the underlying `rusqlite::Connection`.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Upserts session metadata, preserving previously known fields when newer updates omit them.
    pub fn upsert_session(&self, session: &SessionUpsert) -> Result<(), StorageError> {
        upsert_session_on(&self.conn, session, false)
    }

    /// Inserts a batch of canonical [`AgentEvent`] records idempotently (by `event_id`).
    ///
    /// Automatically upserts session metadata, scrubs secrets when `redact_secrets` is enabled,
    /// and updates `command_stats` for completed non-simulator command events.
    pub fn insert_events_batch(&mut self, events: &[AgentEvent]) -> Result<usize, StorageError> {
        self.insert_events_batch_with_options(events, false, None)
    }

    /// Inserts a batch of events with explicit backfill/source metadata flags.
    pub fn insert_events_batch_with_options(
        &mut self,
        events: &[AgentEvent],
        is_backfilled: bool,
        source_path: Option<&str>,
    ) -> Result<usize, StorageError> {
        if events.is_empty() {
            return Ok(0);
        }

        let redact = self.redact_secrets;
        let tx = self.conn.transaction()?;
        let mut inserted = 0usize;

        for raw_event in events {
            let mut event = raw_event.clone();
            if redact {
                event.redact_in_place();
            }

            let status = match event.event_type {
                EventType::PermissionRequest => SessionStatus::Waiting,
                EventType::SessionEnd | EventType::TurnStop => SessionStatus::Done,
                _ => SessionStatus::Running,
            };

            let is_prompt_title =
                event.event_type == EventType::PromptSubmit && !event.summary.is_empty();
            let title = (event.event_type != EventType::SessionStart && !event.summary.is_empty())
                .then(|| truncate_title(&event.summary, 120));

            let ended_at_ms =
                matches!(event.event_type, EventType::SessionEnd | EventType::TurnStop)
                    .then_some(event.timestamp_ms);

            let session_upsert = SessionUpsert {
                session_id: event.session_id.clone(),
                parent_session_id: event.parent_session_id.clone(),
                agent: event.agent.clone(),
                host_app: event.host_app,
                model: event.model.clone(),
                repo_id: event.repo_id.clone(),
                cwd: event.cwd.clone(),
                branch: event.branch.clone(),
                title,
                source_path: source_path.map(str::to_string),
                source_pid: event.source_pid,
                status,
                started_at_ms: event.timestamp_ms,
                last_event_at_ms: event.timestamp_ms,
                ended_at_ms,
                is_backfilled,
            };

            upsert_session_on(&tx, &session_upsert, is_prompt_title)?;

            let payload_str = serde_json::to_string(&event.payload_json)?;
            let changes = tx.execute(
                "INSERT OR IGNORE INTO events (
                    event_id, session_id, turn_id, event_type, ingest_channel,
                    raw_tool, command_sig, summary, payload_json, timestamp_ms, duration_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    event.event_id,
                    event.session_id,
                    event.turn_id,
                    event.event_type.as_str(),
                    event.ingest_channel.as_str(),
                    event.raw_tool,
                    event.command_sig,
                    event.summary,
                    payload_str,
                    event.timestamp_ms,
                    event.duration_ms.map(|v| v as i64),
                ],
            )?;

            if changes > 0 {
                inserted += changes;
                if event.ingest_channel != IngestChannel::Simulator
                    && matches!(event.event_type, EventType::ToolEnd | EventType::ToolFail)
                {
                    if let (Some(cmd_sig), Some(dur_ms)) =
                        (event.command_sig.as_deref(), event.duration_ms)
                    {
                        let succeeded = event.event_type == EventType::ToolEnd;
                        record_command_sample_on(
                            &tx,
                            event.repo_id.as_deref(),
                            cmd_sig,
                            dur_ms,
                            succeeded,
                            event.timestamp_ms,
                        )?;
                    }
                }
            }
        }

        tx.commit()?;
        Ok(inserted)
    }

    /// Upserts a turn record into the `turns` table.
    pub fn upsert_turn(&self, turn: &TurnRecord) -> Result<(), StorageError> {
        let plan_json = if turn.plan_items.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&turn.plan_items)?)
        };

        self.conn.execute(
            "INSERT INTO turns (
                turn_id, session_id, turn_index, prompt_summary, archetype,
                complexity_factor, plan_mode, plan_snapshot_json, retry_rounds,
                started_at_ms, ended_at_ms, duration_ms, outcome
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(turn_id) DO UPDATE SET
                prompt_summary     = COALESCE(excluded.prompt_summary, turns.prompt_summary),
                archetype          = CASE
                    WHEN excluded.archetype != 'unknown' THEN excluded.archetype
                    ELSE turns.archetype
                END,
                complexity_factor  = excluded.complexity_factor,
                plan_mode          = excluded.plan_mode,
                plan_snapshot_json = COALESCE(excluded.plan_snapshot_json, turns.plan_snapshot_json),
                retry_rounds       = MAX(turns.retry_rounds, excluded.retry_rounds),
                ended_at_ms        = COALESCE(excluded.ended_at_ms, turns.ended_at_ms),
                duration_ms        = COALESCE(excluded.duration_ms, turns.duration_ms),
                outcome            = COALESCE(excluded.outcome, turns.outcome)",
            params![
                turn.turn_id,
                turn.session_id,
                turn.turn_index as i64,
                turn.prompt_summary,
                turn.archetype.as_str(),
                turn.complexity_factor,
                turn.plan_mode,
                plan_json,
                turn.retry_rounds as i64,
                turn.started_at_ms,
                turn.ended_at_ms,
                turn.duration_ms.map(|v| v as i64),
                turn.outcome,
            ],
        )?;
        Ok(())
    }

    /// Inserts a completed or active stage span into `stage_spans`, returning its `span_id`.
    pub fn insert_stage_span(&self, span: &StageSpanRow) -> Result<i64, StorageError> {
        self.conn.execute(
            "INSERT INTO stage_spans (
                turn_id, session_id, repo_id, agent, model, archetype,
                stage_kind, stage_label, step_index, retry_round,
                started_at_ms, ended_at_ms, duration_ms, tool_count, fail_count
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                span.turn_id,
                span.session_id,
                span.repo_id,
                span.agent.as_str(),
                span.model,
                span.archetype.as_str(),
                span.stage_kind.as_str(),
                span.stage_label,
                span.step_index.map(|v| v as i64),
                span.retry_round as i64,
                span.started_at_ms,
                span.ended_at_ms,
                span.duration_ms.map(|v| v as i64),
                span.tool_count as i64,
                span.fail_count as i64,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Rebuild from persisted samples once, streaming completed spans in chronological order.
    pub fn load_predictor(&self) -> Result<EtaPredictor, StorageError> {
        let mut predictor = EtaPredictor::new();
        let mut stmt = self.conn.prepare(
            "SELECT repo_id, agent, model, archetype, stage_kind, duration_ms,
                    COALESCE(ended_at_ms, started_at_ms), retry_round
             FROM stage_spans WHERE duration_ms IS NOT NULL ORDER BY started_at_ms",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            predictor.observe_stage_sample(&StageObservation {
                repo_id: row.get(0)?,
                agent: AgentKind::from_str_loose(&row.get::<_, String>(1)?),
                model: row.get(2)?,
                archetype: TaskArchetype::from_str_loose(&row.get::<_, String>(3)?),
                stage_kind: StageKind::from_str_loose(&row.get::<_, String>(4)?)
                    .unwrap_or(StageKind::Coding),
                duration_ms: row.get(5)?,
                observed_at_ms: row.get(6)?,
                retry_round: row.get(7)?,
            });
        }
        for stat in self.list_command_stats(None)? {
            predictor.observe_command_stat(&stat);
        }
        let coverage: Option<f64> = self.conn.query_row(
            "SELECT AVG(actual_remaining_ms <= pred_p80_ms) FROM prediction_snapshots
             WHERE actual_remaining_ms IS NOT NULL",
            [],
            |row| row.get(0),
        )?;
        if let Some(coverage) = coverage {
            predictor.recalibrate_from_p80_coverage(coverage);
        }
        Ok(predictor)
    }

    /// Lists persisted stage spans matching optional `AnalyticsFilter` criteria.
    pub fn list_stage_spans(
        &self,
        filter: &AnalyticsFilter,
    ) -> Result<Vec<StageSpanRow>, StorageError> {
        let mut sql = String::from(
            "SELECT span_id, turn_id, session_id, repo_id, agent, model, archetype,
                    stage_kind, stage_label, step_index, retry_round,
                    started_at_ms, ended_at_ms, duration_ms, tool_count, fail_count
             FROM stage_spans WHERE 1=1",
        );
        let mut bind_values: Vec<SqlValue> = Vec::new();
        append_span_filters(&mut sql, &mut bind_values, filter, now_utc_ms());
        sql.push_str(" ORDER BY started_at_ms ASC");

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind_values), |row| {
            let agent_str: String = row.get(4)?;
            let archetype_str: String = row.get(6)?;
            let stage_str: String = row.get(7)?;
            Ok(StageSpanRow {
                span_id: Some(row.get(0)?),
                turn_id: row.get(1)?,
                session_id: row.get(2)?,
                repo_id: row.get(3)?,
                agent: AgentKind::from_str_loose(&agent_str),
                model: row.get(5)?,
                archetype: TaskArchetype::from_str_loose(&archetype_str),
                stage_kind: StageKind::from_str_loose(&stage_str).unwrap_or(StageKind::Coding),
                stage_label: row.get(8)?,
                step_index: row.get::<_, Option<i64>>(9)?.map(|v| v.max(0) as u32),
                retry_round: row.get::<_, i64>(10)?.max(0) as u32,
                started_at_ms: row.get(11)?,
                ended_at_ms: row.get(12)?,
                duration_ms: row.get::<_, Option<i64>>(13)?.map(|v| v.max(0) as u64),
                tool_count: row.get::<_, i64>(14)?.max(0) as u32,
                fail_count: row.get::<_, i64>(15)?.max(0) as u32,
            })
        })?;

        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    /// Records a single shell command duration sample into `command_stats` (both per-repo and
    /// `__global__` fallback), recomputing rolling P50/P80 and log-normal moments.
    pub fn record_command_sample(
        &self,
        repo_id: Option<&str>,
        command_sig: &str,
        duration_ms: u64,
        succeeded: bool,
        now_ms: i64,
    ) -> Result<(), StorageError> {
        record_command_sample_on(
            &self.conn,
            repo_id,
            command_sig,
            duration_ms,
            succeeded,
            now_ms,
        )
    }

    /// Lists command statistics rows, optionally filtered to one `repo_id`.
    pub fn list_command_stats(
        &self,
        repo_id: Option<&str>,
    ) -> Result<Vec<CommandStatRecord>, StorageError> {
        let mut sql = String::from(
            "SELECT repo_id, command_sig, sample_count, success_count,
                    p50_ms, p80_ms, mean_log_ms, std_log_ms, recent_samples_json, updated_at_ms
             FROM command_stats",
        );
        let mut bind_values: Vec<SqlValue> = Vec::new();
        if let Some(repo) = repo_id {
            sql.push_str(" WHERE repo_id = ?1");
            bind_values.push(SqlValue::Text(repo.to_string()));
        }
        sql.push_str(" ORDER BY COALESCE(p80_ms, 0) DESC, sample_count DESC");

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind_values), |row| {
            let recent_json: String = row.get(8)?;
            let recent_samples_ms: Vec<u64> =
                serde_json::from_str(&recent_json).unwrap_or_default();
            Ok(CommandStatRecord {
                repo_id: row.get(0)?,
                command_sig: row.get(1)?,
                sample_count: row.get::<_, i64>(2)?.max(0) as u64,
                success_count: row.get::<_, i64>(3)?.max(0) as u64,
                p50_ms: row.get::<_, Option<i64>>(4)?.map(|v| v.max(0) as u64),
                p80_ms: row.get::<_, Option<i64>>(5)?.map(|v| v.max(0) as u64),
                mean_log_ms: row.get(6)?,
                std_log_ms: row.get(7)?,
                recent_samples_ms,
                updated_at_ms: row.get(9)?,
            })
        })?;

        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    /// Inserts an ETA prediction snapshot row and returns its `snapshot_id`.
    pub fn insert_prediction_snapshot(
        &self,
        snapshot: &PredictionSnapshotRecord,
    ) -> Result<i64, StorageError> {
        self.conn.execute(
            "INSERT INTO prediction_snapshots (
                session_id, turn_id, span_id, scope, bucket_level, confidence,
                elapsed_ms, pred_p50_ms, pred_p80_ms, pred_low_ms, pred_high_ms,
                reason_text, actual_remaining_ms, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                snapshot.session_id,
                snapshot.turn_id,
                snapshot.span_id,
                snapshot.scope,
                snapshot.bucket_level.as_str(),
                snapshot.confidence.as_str(),
                snapshot.elapsed_ms as i64,
                snapshot.pred_p50_ms as i64,
                snapshot.pred_p80_ms as i64,
                snapshot.pred_low_ms as i64,
                snapshot.pred_high_ms as i64,
                snapshot.reason_text,
                snapshot.actual_remaining_ms.map(|v| v as i64),
                snapshot.created_at_ms,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Backfills `actual_remaining_ms` on unclosed prediction snapshots once a stage or turn ends.
    pub fn backfill_prediction_actuals(
        &self,
        turn_id: &str,
        scope: &str,
        span_id: Option<i64>,
        ended_at_ms: i64,
    ) -> Result<usize, StorageError> {
        let updated = if let Some(sid) = span_id {
            self.conn.execute(
                "UPDATE prediction_snapshots
                 SET actual_remaining_ms = MAX(0, ?1 - created_at_ms)
                 WHERE turn_id = ?2 AND scope = ?3 AND span_id = ?4
                   AND actual_remaining_ms IS NULL",
                params![ended_at_ms, turn_id, scope, sid],
            )?
        } else {
            self.conn.execute(
                "UPDATE prediction_snapshots
                 SET actual_remaining_ms = MAX(0, ?1 - created_at_ms)
                 WHERE turn_id = ?2 AND scope = ?3
                   AND actual_remaining_ms IS NULL",
                params![ended_at_ms, turn_id, scope],
            )?
        };
        Ok(updated)
    }

    /// Retrieves a persisted cold-start backfill cursor for `file_path`.
    pub fn get_cursor(&self, file_path: &str) -> Result<Option<BackfillCursor>, StorageError> {
        let cursor = self
            .conn
            .query_row(
                "SELECT file_path, inode, file_size, mtime_ms, byte_offset, last_scanned_at_ms
                 FROM backfill_cursors WHERE file_path = ?1",
                params![file_path],
                |row| {
                    Ok(BackfillCursor {
                        file_path: row.get(0)?,
                        inode: row.get::<_, Option<i64>>(1)?.map(|v| v as u64),
                        file_size: row.get::<_, i64>(2)?.max(0) as u64,
                        mtime_ms: row.get(3)?,
                        byte_offset: row.get::<_, i64>(4)?.max(0) as u64,
                        last_scanned_at_ms: row.get(5)?,
                    })
                },
            )
            .optional()?;
        Ok(cursor)
    }

    /// Inserts or updates a cold-start backfill cursor.
    pub fn upsert_cursor(&self, cursor: &BackfillCursor) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT INTO backfill_cursors (
                file_path, inode, file_size, mtime_ms, byte_offset, last_scanned_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(file_path) DO UPDATE SET
                inode = excluded.inode,
                file_size = excluded.file_size,
                mtime_ms = excluded.mtime_ms,
                byte_offset = excluded.byte_offset,
                last_scanned_at_ms = excluded.last_scanned_at_ms",
            params![
                cursor.file_path,
                cursor.inode.map(|v| v as i64),
                cursor.file_size as i64,
                cursor.mtime_ms,
                cursor.byte_offset as i64,
                cursor.last_scanned_at_ms,
            ],
        )?;
        Ok(())
    }

    /// Queries aggregated analytics (stage breakdown, slowest commands, MAE/P80 trend).
    pub fn get_analytics(&self, filter: &AnalyticsFilter) -> Result<AnalyticsReport, StorageError> {
        let now_ms = now_utc_ms();

        // 1. Session & turn counts matching filter
        let mut sess_sql = String::from("SELECT COUNT(*) FROM sessions WHERE 1=1");
        let mut sess_binds: Vec<SqlValue> = Vec::new();
        append_session_filters(&mut sess_sql, &mut sess_binds, filter, now_ms, "");
        let total_sessions: u64 = self
            .conn
            .query_row(&sess_sql, params_from_iter(sess_binds), |row| {
                row.get::<_, i64>(0)
            })?
            .max(0) as u64;

        let mut turns_sql = String::from(
            "SELECT COUNT(*), COALESCE(AVG(t.duration_ms), 0.0)
             FROM turns t
             JOIN sessions s ON s.session_id = t.session_id
             WHERE 1=1",
        );
        let mut turns_binds: Vec<SqlValue> = Vec::new();
        append_session_filters(&mut turns_sql, &mut turns_binds, filter, now_ms, "s.");
        let (total_turns, avg_turn_duration_ms): (u64, u64) =
            self.conn
                .query_row(&turns_sql, params_from_iter(turns_binds), |row| {
                    let count = row.get::<_, i64>(0)?.max(0) as u64;
                    let avg = row.get::<_, f64>(1)?.max(0.0).round() as u64;
                    Ok((count, avg))
                })?;

        // 2. Stage breakdown from stage_spans
        let spans = self.list_stage_spans(filter)?;
        let mut stage_buckets: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        let mut total_stage_ms: u64 = 0;
        for span in &spans {
            if let Some(dur) = span.duration_ms {
                stage_buckets
                    .entry(span.stage_kind.as_str().to_string())
                    .or_default()
                    .push(dur);
                total_stage_ms = total_stage_ms.saturating_add(dur);
            }
        }
        let mut stage_breakdown = Vec::with_capacity(stage_buckets.len());
        for (stage_key, mut durs) in stage_buckets {
            durs.sort_unstable();
            let count = durs.len() as u64;
            let sum: u64 = durs.iter().copied().sum();
            let avg = sum.checked_div(count).unwrap_or(0);
            let p50 = percentile_u64(&durs, 0.50);
            let p80 = percentile_u64(&durs, 0.80);
            let share_pct = if total_stage_ms > 0 {
                (sum as f64 / total_stage_ms as f64) * 100.0
            } else {
                0.0
            };
            stage_breakdown.push(StageBreakdownItem {
                stage_kind: StageKind::from_str_loose(&stage_key).unwrap_or(StageKind::Coding),
                avg_duration_ms: avg,
                p50_duration_ms: p50,
                p80_duration_ms: p80,
                share_pct: (share_pct * 10.0).round() / 10.0,
                sample_count: count,
            });
        }
        stage_breakdown.sort_by_key(|a| std::cmp::Reverse(a.avg_duration_ms));

        // 3. Slowest commands leaderboard
        let all_cmds = self.list_command_stats(filter.repo_id.as_deref())?;
        let has_repo_specific = all_cmds.iter().any(|c| c.repo_id != GLOBAL_REPO_ID);
        let slowest_commands: Vec<CommandLeaderboardItem> = all_cmds
            .into_iter()
            .filter(|c| {
                filter.repo_id.is_some() || !has_repo_specific || c.repo_id != GLOBAL_REPO_ID
            })
            .take(20)
            .map(|c| {
                let success_rate = if c.sample_count > 0 {
                    c.success_count as f64 / c.sample_count as f64
                } else {
                    0.0
                };
                CommandLeaderboardItem {
                    repo_id: c.repo_id,
                    command_sig: c.command_sig,
                    sample_count: c.sample_count,
                    success_rate,
                    fail_rate: (1.0 - success_rate).max(0.0),
                    p50_ms: c.p50_ms.unwrap_or(0),
                    p80_ms: c.p80_ms.unwrap_or(0),
                }
            })
            .collect();

        // 4. Prediction accuracy trend (MAE & P80 coverage by UTC day)
        let mut pred_sql = String::from(
            "SELECT p.created_at_ms, p.pred_p50_ms, p.pred_p80_ms, p.actual_remaining_ms
             FROM prediction_snapshots p
             LEFT JOIN sessions s ON s.session_id = p.session_id
             WHERE p.actual_remaining_ms IS NOT NULL",
        );
        let mut pred_binds: Vec<SqlValue> = Vec::new();
        append_session_filters(&mut pred_sql, &mut pred_binds, filter, now_ms, "s.");
        pred_sql.push_str(" ORDER BY p.created_at_ms ASC");

        let mut pred_stmt = self.conn.prepare(&pred_sql)?;
        let pred_rows = pred_stmt.query_map(params_from_iter(pred_binds), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?.max(0) as u64,
                row.get::<_, i64>(2)?.max(0) as u64,
                row.get::<_, i64>(3)?.max(0) as u64,
            ))
        })?;

        let mut daily_acc: BTreeMap<String, (u128, u64, u64)> = BTreeMap::new();
        let mut total_abs_err: u128 = 0;
        let mut total_p80_hits: u64 = 0;
        let mut total_preds: u64 = 0;

        for row in pred_rows {
            let (ts, p50, p80, actual) = row?;
            let abs_err = p50.abs_diff(actual) as u128;
            let hit = u64::from(actual <= p80);
            total_abs_err += abs_err;
            total_p80_hits += hit;
            total_preds += 1;

            let day_label = format_utc_day(ts);
            let entry = daily_acc.entry(day_label).or_insert((0, 0, 0));
            entry.0 += abs_err;
            entry.1 += hit;
            entry.2 += 1;
        }

        let overall_mae_ms = if total_preds > 0 {
            (total_abs_err / total_preds as u128) as u64
        } else {
            0
        };
        let overall_p80_coverage = if total_preds > 0 {
            total_p80_hits as f64 / total_preds as f64
        } else {
            0.0
        };

        let accuracy_trend: Vec<AccuracyPoint> = daily_acc
            .into_iter()
            .map(|(date, (err_sum, hits, count))| AccuracyPoint {
                date,
                mae_ms: (err_sum / count.max(1) as u128) as u64,
                p80_coverage: hits as f64 / count.max(1) as f64,
                snapshot_count: count,
            })
            .collect();

        // 5. Available filter facets
        let available_repos = self.distinct_session_strings("repo_id")?;
        let available_models = self.distinct_session_strings("model")?;
        let available_agents = self
            .distinct_session_strings("agent")?
            .into_iter()
            .map(|s| AgentKind::from_str_loose(&s))
            .collect();

        Ok(AnalyticsReport {
            total_sessions,
            total_turns,
            overall_mae_ms,
            overall_p80_coverage,
            avg_turn_duration_ms,
            stage_breakdown,
            slowest_commands,
            accuracy_trend,
            available_repos,
            available_agents,
            available_models,
            db_size_bytes: self.db_size_bytes(),
        })
    }

    /// Lists paginated historical sessions matching `query`.
    pub fn list_history_sessions(
        &self,
        query: &HistoryQuery,
    ) -> Result<PagedSessions, StorageError> {
        let page = query.page.max(1);
        let page_size = query.page_size.clamp(1, 200);
        let offset = (page - 1) as i64 * page_size as i64;
        let now_ms = now_utc_ms();

        let mut where_clause = String::from(" WHERE 1=1");
        let mut binds: Vec<SqlValue> = Vec::new();

        if let Some(repo) = &query.repo_id {
            binds.push(SqlValue::Text(repo.clone()));
            where_clause.push_str(&format!(" AND s.repo_id = ?{}", binds.len()));
        }
        if let Some(agent) = &query.agent {
            binds.push(SqlValue::Text(agent.as_str().to_string()));
            where_clause.push_str(&format!(" AND s.agent = ?{}", binds.len()));
        }
        if let Some(model) = &query.model {
            binds.push(SqlValue::Text(model.clone()));
            where_clause.push_str(&format!(" AND s.model = ?{}", binds.len()));
        }
        if let Some(status) = &query.status {
            binds.push(SqlValue::Text(status.as_str().to_string()));
            where_clause.push_str(&format!(" AND s.status = ?{}", binds.len()));
        }
        if let Some(days) = query.days {
            let cutoff = now_ms - (days as i64) * 86_400_000;
            binds.push(SqlValue::Integer(cutoff));
            where_clause.push_str(&format!(" AND s.started_at_ms >= ?{}", binds.len()));
        }
        if let Some(search) = &query.search {
            let trimmed = search.trim();
            if !trimmed.is_empty() {
                let pattern = format!("%{trimmed}%");
                binds.push(SqlValue::Text(pattern));
                let p = binds.len();
                where_clause.push_str(&format!(
                    " AND (COALESCE(s.title, '') LIKE ?{p} OR COALESCE(s.branch, '') LIKE ?{p} OR COALESCE(s.repo_id, '') LIKE ?{p} OR s.session_id LIKE ?{p})"
                ));
            }
        }

        let count_sql = format!("SELECT COUNT(*) FROM sessions s{where_clause}");
        let total: u64 = self
            .conn
            .query_row(&count_sql, params_from_iter(binds.clone()), |row| {
                row.get::<_, i64>(0)
            })?
            .max(0) as u64;

        let mut list_binds = binds;
        list_binds.push(SqlValue::Integer(page_size as i64));
        let limit_idx = list_binds.len();
        list_binds.push(SqlValue::Integer(offset));
        let offset_idx = list_binds.len();

        let list_sql = format!(
            "SELECT s.session_id, s.agent, s.host_app, s.model, s.repo_id, s.branch,
                    COALESCE(s.title, s.session_id), s.status,
                    (SELECT COUNT(*) FROM turns t WHERE t.session_id = s.session_id) AS turn_count,
                    COALESCE((SELECT SUM(t.retry_rounds) FROM turns t WHERE t.session_id = s.session_id), 0) AS retry_rounds,
                    s.started_at_ms, s.last_event_at_ms, s.ended_at_ms, s.is_backfilled
             FROM sessions s{where_clause}
             ORDER BY s.started_at_ms DESC
             LIMIT ?{limit_idx} OFFSET ?{offset_idx}"
        );

        let mut stmt = self.conn.prepare(&list_sql)?;
        let rows = stmt.query_map(params_from_iter(list_binds), map_session_summary_row)?;

        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }

        Ok(PagedSessions {
            items,
            total,
            page,
            page_size,
        })
    }

    /// Loads the complete local trace (`turns`, `stage_spans`, `events`, `predictions`) for one session.
    pub fn get_session_trace(
        &self,
        session_id: &str,
    ) -> Result<Option<SessionTrace>, StorageError> {
        let session = self
            .conn
            .query_row(
                "SELECT s.session_id, s.agent, s.host_app, s.model, s.repo_id, s.branch,
                        COALESCE(s.title, s.session_id), s.status,
                        (SELECT COUNT(*) FROM turns t WHERE t.session_id = s.session_id),
                        COALESCE((SELECT SUM(t.retry_rounds) FROM turns t WHERE t.session_id = s.session_id), 0),
                        s.started_at_ms, s.last_event_at_ms, s.ended_at_ms, s.is_backfilled
                 FROM sessions s WHERE s.session_id = ?1",
                params![session_id],
                map_session_summary_row,
            )
            .optional()?;

        let Some(session) = session else {
            return Ok(None);
        };

        // Turns
        let mut turn_stmt = self.conn.prepare(
            "SELECT turn_id, session_id, turn_index, prompt_summary, archetype,
                    complexity_factor, plan_mode, plan_snapshot_json, retry_rounds,
                    started_at_ms, ended_at_ms, duration_ms, outcome
             FROM turns WHERE session_id = ?1 ORDER BY turn_index ASC, started_at_ms ASC",
        )?;
        let turns = turn_stmt
            .query_map(params![session_id], |row| {
                let archetype_str: String = row.get(4)?;
                let plan_json: Option<String> = row.get(7)?;
                let plan_items: Vec<PlanItem> = plan_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or_default();
                Ok(TurnRecord {
                    turn_id: row.get(0)?,
                    session_id: row.get(1)?,
                    turn_index: row.get::<_, i64>(2)?.max(0) as u32,
                    prompt_summary: row.get(3)?,
                    archetype: TaskArchetype::from_str_loose(&archetype_str),
                    complexity_factor: row.get(5)?,
                    plan_mode: row.get(6)?,
                    plan_items,
                    retry_rounds: row.get::<_, i64>(8)?.max(0) as u32,
                    started_at_ms: row.get(9)?,
                    ended_at_ms: row.get(10)?,
                    duration_ms: row.get::<_, Option<i64>>(11)?.map(|v| v.max(0) as u64),
                    outcome: row.get(12)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        // Stage spans
        let mut span_stmt = self.conn.prepare(
            "SELECT span_id, turn_id, session_id, stage_kind, stage_label, step_index,
                    retry_round, started_at_ms, ended_at_ms, duration_ms, tool_count, fail_count
             FROM stage_spans WHERE session_id = ?1 ORDER BY started_at_ms ASC, span_id ASC",
        )?;
        let stage_spans = span_stmt
            .query_map(params![session_id], |row| {
                let stage_str: String = row.get(3)?;
                Ok(StageSpanRecord {
                    span_id: row.get(0)?,
                    turn_id: row.get(1)?,
                    session_id: row.get(2)?,
                    stage_kind: StageKind::from_str_loose(&stage_str).unwrap_or(StageKind::Coding),
                    stage_label: row.get(4)?,
                    step_index: row.get::<_, Option<i64>>(5)?.map(|v| v.max(0) as u32),
                    retry_round: row.get::<_, i64>(6)?.max(0) as u32,
                    started_at_ms: row.get(7)?,
                    ended_at_ms: row.get(8)?,
                    duration_ms: row.get::<_, Option<i64>>(9)?.map(|v| v.max(0) as u64),
                    tool_count: row.get::<_, i64>(10)?.max(0) as u32,
                    fail_count: row.get::<_, i64>(11)?.max(0) as u32,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        // Events
        let mut event_stmt = self.conn.prepare(
            "SELECT event_id, session_id, turn_id, event_type, ingest_channel,
                    raw_tool, command_sig, summary, payload_json, timestamp_ms, duration_ms
             FROM events WHERE session_id = ?1 ORDER BY timestamp_ms ASC, rowid ASC",
        )?;
        let events = event_stmt
            .query_map(params![session_id], |row| {
                let et_str: String = row.get(3)?;
                let ch_str: String = row.get(4)?;
                let payload_str: String = row.get(8)?;
                let payload_json: Value = serde_json::from_str(&payload_str)
                    .unwrap_or_else(|_| Value::Object(serde_json::Map::new()));
                Ok(EventRecord {
                    event_id: row.get(0)?,
                    session_id: row.get(1)?,
                    turn_id: row.get(2)?,
                    event_type: EventType::from_str_loose(&et_str)
                        .unwrap_or(EventType::Notification),
                    ingest_channel: IngestChannel::from_str_loose(&ch_str)
                        .unwrap_or(IngestChannel::Transcript),
                    raw_tool: row.get(5)?,
                    command_sig: row.get(6)?,
                    summary: row.get(7)?,
                    payload_json,
                    timestamp_ms: row.get(9)?,
                    duration_ms: row.get::<_, Option<i64>>(10)?.map(|v| v.max(0) as u64),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        // Predictions
        let mut pred_stmt = self.conn.prepare(
            "SELECT snapshot_id, session_id, turn_id, span_id, scope, bucket_level, confidence,
                    elapsed_ms, pred_p50_ms, pred_p80_ms, pred_low_ms, pred_high_ms,
                    reason_text, actual_remaining_ms, created_at_ms
             FROM prediction_snapshots WHERE session_id = ?1 ORDER BY created_at_ms ASC, snapshot_id ASC",
        )?;
        let predictions = pred_stmt
            .query_map(params![session_id], |row| {
                let level_str: String = row.get(5)?;
                let conf_str: String = row.get(6)?;
                Ok(PredictionSnapshotRecord {
                    snapshot_id: row.get(0)?,
                    session_id: row.get(1)?,
                    turn_id: row.get(2)?,
                    span_id: row.get(3)?,
                    scope: row.get(4)?,
                    bucket_level: parse_bucket_level(&level_str),
                    confidence: ConfidenceLevel::from_str_loose(&conf_str),
                    elapsed_ms: row.get::<_, i64>(7)?.max(0) as u64,
                    pred_p50_ms: row.get::<_, i64>(8)?.max(0) as u64,
                    pred_p80_ms: row.get::<_, i64>(9)?.max(0) as u64,
                    pred_low_ms: row.get::<_, i64>(10)?.max(0) as u64,
                    pred_high_ms: row.get::<_, i64>(11)?.max(0) as u64,
                    reason_text: row.get(12)?,
                    actual_remaining_ms: row.get::<_, Option<i64>>(13)?.map(|v| v.max(0) as u64),
                    created_at_ms: row.get(14)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Some(SessionTrace {
            session,
            turns,
            stage_spans,
            events,
            predictions,
        }))
    }

    /// Recomputes `command_stats` and stage-bucket counts cleanly from non-simulator archive rows.
    pub fn retrain_baseline(&mut self) -> Result<RetrainSummary, StorageError> {
        let start = Instant::now();
        let tx = self.conn.transaction()?;

        tx.execute("DELETE FROM command_stats", [])?;

        #[derive(Default)]
        struct CommandAccumulator {
            sample_count: u64,
            success_count: u64,
            samples: Vec<u64>,
            updated_at_ms: i64,
        }

        // Collect all non-simulator completed command events joined with session repo_id
        let mut cmd_samples: HashMap<(String, String), CommandAccumulator> = HashMap::new();
        {
            let mut stmt = tx.prepare(
                "SELECT s.repo_id, e.command_sig, e.event_type, e.duration_ms, e.timestamp_ms
                 FROM events e
                 JOIN sessions s ON s.session_id = e.session_id
                 WHERE e.ingest_channel != 'simulator'
                   AND e.command_sig IS NOT NULL
                   AND e.duration_ms IS NOT NULL
                   AND e.event_type IN ('tool_end', 'tool_fail')
                 ORDER BY e.timestamp_ms ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?.max(0) as u64,
                    row.get::<_, i64>(4)?,
                ))
            })?;

            for row in rows {
                let (repo_opt, sig, et, dur_ms, ts) = row?;
                let ok = et == "tool_end";
                let mut keys = vec![(GLOBAL_REPO_ID.to_string(), sig.clone())];
                if let Some(repo) = repo_opt.filter(|r| !r.is_empty() && r != GLOBAL_REPO_ID) {
                    keys.push((repo, sig));
                }
                for key in keys {
                    let entry = cmd_samples
                        .entry(key)
                        .or_insert_with(|| CommandAccumulator {
                            updated_at_ms: ts,
                            ..Default::default()
                        });
                    entry.sample_count += 1;
                    if ok {
                        entry.success_count += 1;
                    }
                    entry.samples.push(dur_ms);
                    if entry.samples.len() > MAX_COMMAND_SAMPLES {
                        entry.samples.remove(0);
                    }
                    entry.updated_at_ms = entry.updated_at_ms.max(ts);
                }
            }
        }

        let commands_updated = cmd_samples.len() as u64;
        for ((repo_id, command_sig), acc) in cmd_samples {
            let (p50, p80, mean_log, std_log) = compute_distribution_stats(&acc.samples);
            let samples_json = serde_json::to_string(&acc.samples)?;
            tx.execute(
                "INSERT INTO command_stats (
                    repo_id, command_sig, sample_count, success_count,
                    p50_ms, p80_ms, mean_log_ms, std_log_ms, recent_samples_json, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    repo_id,
                    command_sig,
                    acc.sample_count as i64,
                    acc.success_count as i64,
                    p50.map(|v| v as i64),
                    p80.map(|v| v as i64),
                    mean_log,
                    std_log,
                    samples_json,
                    acc.updated_at_ms,
                ],
            )?;
        }

        // Count distinct stage buckets & sessions in stage_spans + sessions
        let buckets_updated: u64 = tx
            .query_row(
                "SELECT COUNT(*) FROM (
                    SELECT DISTINCT COALESCE(repo_id, ''), agent, COALESCE(model, ''), archetype, stage_kind
                    FROM stage_spans
                    WHERE duration_ms IS NOT NULL
                 )",
                [],
                |row| row.get::<_, i64>(0),
            )?
            .max(0) as u64;

        let sessions_processed: u64 = tx
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| {
                row.get::<_, i64>(0)
            })?
            .max(0) as u64;

        tx.commit()?;

        Ok(RetrainSummary {
            buckets_updated,
            commands_updated,
            sessions_processed,
            duration_ms: start.elapsed().as_millis() as u64,
        })
    }

    /// Exports a consistent SQLite snapshot of the local archive to `dest` via `VACUUM INTO`
    /// onto a sibling temporary file followed by atomic rename.
    pub fn export_archive(&self, dest: &Path) -> Result<ArchiveOpResult, StorageError> {
        if self
            .db_path
            .as_deref()
            .is_some_and(|live| same_file_path(live, dest))
        {
            return Err(StorageError::InvalidArchive(
                "export destination must not overwrite the active database".to_string(),
            ));
        }

        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let tmp_path = parent.join(format!(".deepdeep-export-{}.db.tmp", Uuid::new_v4()));
        let tmp_str = tmp_path.to_string_lossy().into_owned();

        if let Err(err) = self.conn.execute("VACUUM INTO ?1", params![tmp_str]) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }

        if let Err(err) = fs::rename(&tmp_path, dest) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }

        let bytes = fs::metadata(dest)?.len();
        Ok(ArchiveOpResult {
            ok: true,
            path: dest.to_string_lossy().into_owned(),
            bytes,
            message: format!("Exported SQLite archive ({bytes} bytes)"),
        })
    }

    /// Validates (read-only + integrity + column schema) and restores a previously exported
    /// SQLite archive from `src` into this database using explicit column lists.
    pub fn import_archive(&mut self, src: &Path) -> Result<ArchiveOpResult, StorageError> {
        if !src.is_file() {
            return Err(StorageError::NotFound(src.to_string_lossy().into_owned()));
        }
        if self
            .db_path
            .as_deref()
            .is_some_and(|live| same_file_path(live, src))
        {
            return Err(StorageError::InvalidArchive(
                "import source must not be the active database".to_string(),
            ));
        }

        let src_conn = Connection::open_with_flags(
            src,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        validate_archive_schema(&src_conn)?;
        drop(src_conn);

        let src_str = src.to_string_lossy().into_owned();
        self.conn
            .execute("ATTACH DATABASE ?1 AS import_db", params![src_str])?;

        let copy_res = (|| -> Result<(), StorageError> {
            let tx = self.conn.transaction()?;
            let clear_order = [
                "prediction_snapshots",
                "command_stats",
                "events",
                "stage_spans",
                "turns",
                "sessions",
                "backfill_cursors",
            ];
            for table in clear_order {
                tx.execute(&format!("DELETE FROM main.{table}"), [])?;
            }

            for (table, cols) in ARCHIVE_TABLE_COLUMNS {
                let exists: Option<String> = tx
                    .query_row(
                        "SELECT name FROM import_db.sqlite_master WHERE type = 'table' AND name = ?1",
                        params![table],
                        |row| row.get(0),
                    )
                    .optional()?;
                if exists.is_some() {
                    let col_list = cols.join(", ");
                    tx.execute(
                        &format!(
                            "INSERT INTO main.{table} ({col_list}) SELECT {col_list} FROM import_db.{table}"
                        ),
                        [],
                    )?;
                }
            }

            tx.commit()?;
            Ok(())
        })();

        let detach_res = self.conn.execute("DETACH DATABASE import_db", []);
        copy_res?;
        detach_res?;

        migrations::run_migrations(&self.conn)?;

        let bytes = fs::metadata(src)?.len();
        Ok(ArchiveOpResult {
            ok: true,
            path: src.to_string_lossy().into_owned(),
            bytes,
            message: format!("Imported SQLite archive ({bytes} bytes)"),
        })
    }

    /// Prunes granular rows from `events` older than `older_than_days` while retaining summary
    /// tables (`sessions`, `turns`, `stage_spans`, `command_stats`).
    pub fn prune_old_events(&mut self, older_than_days: u32) -> Result<u64, StorageError> {
        let cutoff_ms = now_utc_ms() - (older_than_days as i64) * 86_400_000;
        let deleted = self.conn.execute(
            "DELETE FROM events WHERE timestamp_ms < ?1",
            params![cutoff_ms],
        )?;
        Ok(deleted as u64)
    }

    /// Returns total on-disk bytes for the SQLite archive (including WAL/SHM files) or
    /// approximate in-memory page allocation size.
    pub fn db_size_bytes(&self) -> u64 {
        if let Some(path) = &self.db_path {
            let mut total = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            for suffix in ["-wal", "-shm"] {
                let mut sidecar = path.as_os_str().to_os_string();
                sidecar.push(suffix);
                total = total.saturating_add(
                    fs::metadata(PathBuf::from(sidecar))
                        .map(|m| m.len())
                        .unwrap_or(0),
                );
            }
            return total;
        }

        let pages: i64 = self
            .conn
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .unwrap_or(0);
        let page_size: i64 = self
            .conn
            .query_row("PRAGMA page_size", [], |r| r.get(0))
            .unwrap_or(4096);
        (pages.max(0) as u64).saturating_mul(page_size.max(0) as u64)
    }

    fn distinct_session_strings(&self, column: &str) -> Result<Vec<String>, StorageError> {
        let sql = format!(
            "SELECT DISTINCT {column} FROM sessions WHERE {column} IS NOT NULL AND {column} != '' ORDER BY {column} ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let values = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<BTreeSet<_>, _>>()?;
        Ok(values.into_iter().collect())
    }
}

fn upsert_session_on(
    conn: &Connection,
    session: &SessionUpsert,
    prefer_title: bool,
) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO sessions (
            session_id, parent_session_id, agent, host_app, model, repo_id, cwd, branch,
            title, source_path, source_pid, status, started_at_ms, last_event_at_ms,
            ended_at_ms, is_backfilled
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
         ON CONFLICT(session_id) DO UPDATE SET
            parent_session_id = COALESCE(excluded.parent_session_id, sessions.parent_session_id),
            host_app          = CASE
                WHEN excluded.host_app != 'unknown' THEN excluded.host_app
                ELSE sessions.host_app
            END,
            model             = COALESCE(excluded.model, sessions.model),
            repo_id           = COALESCE(excluded.repo_id, sessions.repo_id),
            cwd               = COALESCE(excluded.cwd, sessions.cwd),
            branch            = COALESCE(excluded.branch, sessions.branch),
            title             = CASE
                WHEN ?17 != 0 AND excluded.title IS NOT NULL THEN excluded.title
                ELSE COALESCE(sessions.title, excluded.title)
            END,
            source_path       = COALESCE(excluded.source_path, sessions.source_path),
            source_pid        = COALESCE(excluded.source_pid, sessions.source_pid),
            status            = CASE
                WHEN excluded.last_event_at_ms >= sessions.last_event_at_ms THEN excluded.status
                ELSE sessions.status
            END,
            started_at_ms     = MIN(sessions.started_at_ms, excluded.started_at_ms),
            last_event_at_ms  = MAX(sessions.last_event_at_ms, excluded.last_event_at_ms),
            ended_at_ms       = COALESCE(excluded.ended_at_ms, sessions.ended_at_ms),
            is_backfilled     = MIN(sessions.is_backfilled, excluded.is_backfilled)",
        params![
            session.session_id,
            session.parent_session_id,
            session.agent.as_str(),
            session.host_app.as_str(),
            session.model,
            session.repo_id,
            session.cwd,
            session.branch,
            session.title,
            session.source_path,
            session.source_pid.map(|v| v as i64),
            session.status.as_str(),
            session.started_at_ms,
            session.last_event_at_ms,
            session.ended_at_ms,
            i64::from(session.is_backfilled),
            i64::from(prefer_title),
        ],
    )?;
    Ok(())
}

fn record_command_sample_on(
    conn: &Connection,
    repo_id: Option<&str>,
    command_sig: &str,
    duration_ms: u64,
    succeeded: bool,
    now_ms: i64,
) -> Result<(), StorageError> {
    let mut targets = vec![GLOBAL_REPO_ID];
    if let Some(repo) = repo_id.filter(|r| !r.is_empty() && *r != GLOBAL_REPO_ID) {
        targets.push(repo);
    }

    for target_repo in targets {
        let existing: Option<(i64, i64, String)> = conn
            .query_row(
                "SELECT sample_count, success_count, recent_samples_json
                 FROM command_stats WHERE repo_id = ?1 AND command_sig = ?2",
                params![target_repo, command_sig],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;

        let (mut sample_count, mut success_count, mut samples) = match existing {
            Some((sc, okc, json_str)) => (
                sc.max(0) as u64,
                okc.max(0) as u64,
                serde_json::from_str::<Vec<u64>>(&json_str).unwrap_or_default(),
            ),
            None => (0u64, 0u64, Vec::new()),
        };

        sample_count += 1;
        if succeeded {
            success_count += 1;
        }
        samples.push(duration_ms);
        if samples.len() > MAX_COMMAND_SAMPLES {
            samples.remove(0);
        }

        let (p50, p80, mean_log, std_log) = compute_distribution_stats(&samples);
        let samples_json = serde_json::to_string(&samples)?;

        conn.execute(
            "INSERT INTO command_stats (
                repo_id, command_sig, sample_count, success_count,
                p50_ms, p80_ms, mean_log_ms, std_log_ms, recent_samples_json, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(repo_id, command_sig) DO UPDATE SET
                sample_count = excluded.sample_count,
                success_count = excluded.success_count,
                p50_ms = excluded.p50_ms,
                p80_ms = excluded.p80_ms,
                mean_log_ms = excluded.mean_log_ms,
                std_log_ms = excluded.std_log_ms,
                recent_samples_json = excluded.recent_samples_json,
                updated_at_ms = excluded.updated_at_ms",
            params![
                target_repo,
                command_sig,
                sample_count as i64,
                success_count as i64,
                p50.map(|v| v as i64),
                p80.map(|v| v as i64),
                mean_log,
                std_log,
                samples_json,
                now_ms,
            ],
        )?;
    }

    Ok(())
}

fn compute_distribution_stats(samples: &[u64]) -> (Option<u64>, Option<u64>, Option<f64>, Option<f64>) {
    if samples.is_empty() {
        return (None, None, None, None);
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let p50 = percentile_u64(&sorted, 0.50);
    let p80 = percentile_u64(&sorted, 0.80);

    let logs: Vec<f64> = sorted.iter().map(|&v| (v.max(1) as f64).ln()).collect();
    let n = logs.len() as f64;
    let mean = logs.iter().sum::<f64>() / n;
    let var = if logs.len() > 1 {
        logs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0)
    } else {
        0.0
    };
    (Some(p50), Some(p80), Some(mean), Some(var.sqrt()))
}

fn percentile_u64(sorted: &[u64], pct: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() - 1) as f64 * pct.clamp(0.0, 1.0)).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn append_span_filters(
    sql: &mut String,
    binds: &mut Vec<SqlValue>,
    filter: &AnalyticsFilter,
    now_ms: i64,
) {
    if let Some(repo) = &filter.repo_id {
        binds.push(SqlValue::Text(repo.clone()));
        sql.push_str(&format!(" AND repo_id = ?{}", binds.len()));
    }
    if let Some(agent) = &filter.agent {
        binds.push(SqlValue::Text(agent.as_str().to_string()));
        sql.push_str(&format!(" AND agent = ?{}", binds.len()));
    }
    if let Some(model) = &filter.model {
        binds.push(SqlValue::Text(model.clone()));
        sql.push_str(&format!(" AND model = ?{}", binds.len()));
    }
    if let Some(days) = filter.days {
        let cutoff = now_ms - (days as i64) * 86_400_000;
        binds.push(SqlValue::Integer(cutoff));
        sql.push_str(&format!(" AND started_at_ms >= ?{}", binds.len()));
    }
}

fn append_session_filters(
    sql: &mut String,
    binds: &mut Vec<SqlValue>,
    filter: &AnalyticsFilter,
    now_ms: i64,
    alias: &str,
) {
    if let Some(repo) = &filter.repo_id {
        binds.push(SqlValue::Text(repo.clone()));
        sql.push_str(&format!(" AND {alias}repo_id = ?{}", binds.len()));
    }
    if let Some(agent) = &filter.agent {
        binds.push(SqlValue::Text(agent.as_str().to_string()));
        sql.push_str(&format!(" AND {alias}agent = ?{}", binds.len()));
    }
    if let Some(model) = &filter.model {
        binds.push(SqlValue::Text(model.clone()));
        sql.push_str(&format!(" AND {alias}model = ?{}", binds.len()));
    }
    if let Some(days) = filter.days {
        let cutoff = now_ms - (days as i64) * 86_400_000;
        binds.push(SqlValue::Integer(cutoff));
        sql.push_str(&format!(" AND {alias}started_at_ms >= ?{}", binds.len()));
    }
}

fn map_session_summary_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionSummary> {
    let agent_str: String = row.get(1)?;
    let host_str: String = row.get(2)?;
    let status_str: String = row.get(7)?;
    let started_at_ms: i64 = row.get(10)?;
    let last_event_at_ms: i64 = row.get(11)?;
    let ended_at_ms: Option<i64> = row.get(12)?;
    let end_ref = ended_at_ms.unwrap_or(last_event_at_ms);
    let duration_ms = end_ref.saturating_sub(started_at_ms).max(0) as u64;

    Ok(SessionSummary {
        session_id: row.get(0)?,
        agent: AgentKind::from_str_loose(&agent_str),
        host_app: HostApp::from_str_loose(&host_str),
        model: row.get(3)?,
        repo_id: row.get(4)?,
        branch: row.get(5)?,
        title: row.get(6)?,
        status: SessionStatus::from_str_loose(&status_str),
        turn_count: row.get::<_, i64>(8)?.max(0) as u32,
        retry_rounds: row.get::<_, i64>(9)?.max(0) as u32,
        duration_ms,
        started_at_ms,
        ended_at_ms,
        is_backfilled: row.get::<_, i64>(13)? != 0,
    })
}

fn parse_bucket_level(raw: &str) -> BucketLevel {
    match raw.trim().to_ascii_uppercase().as_str() {
        "L1" => BucketLevel::L1,
        "L2" => BucketLevel::L2,
        "L3" => BucketLevel::L3,
        "L4" => BucketLevel::L4,
        _ => BucketLevel::L5,
    }
}

fn format_utc_day(timestamp_ms: i64) -> String {
    Utc.timestamp_millis_opt(timestamp_ms)
        .single()
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "1970-01-01".to_string())
}

fn truncate_title(input: &str, max_chars: usize) -> String {
    let single_line: String = input.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.chars().count() <= max_chars {
        return single_line;
    }
    let mut out: String = single_line.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

const ARCHIVE_TABLE_COLUMNS: &[(&str, &[&str])] = &[
    (
        "sessions",
        &[
            "session_id",
            "parent_session_id",
            "agent",
            "host_app",
            "model",
            "repo_id",
            "cwd",
            "branch",
            "title",
            "source_path",
            "source_pid",
            "status",
            "started_at_ms",
            "last_event_at_ms",
            "ended_at_ms",
            "is_backfilled",
        ],
    ),
    (
        "turns",
        &[
            "turn_id",
            "session_id",
            "turn_index",
            "prompt_summary",
            "archetype",
            "complexity_factor",
            "plan_mode",
            "plan_snapshot_json",
            "retry_rounds",
            "started_at_ms",
            "ended_at_ms",
            "duration_ms",
            "outcome",
        ],
    ),
    (
        "stage_spans",
        &[
            "span_id",
            "turn_id",
            "session_id",
            "repo_id",
            "agent",
            "model",
            "archetype",
            "stage_kind",
            "stage_label",
            "step_index",
            "retry_round",
            "started_at_ms",
            "ended_at_ms",
            "duration_ms",
            "tool_count",
            "fail_count",
        ],
    ),
    (
        "events",
        &[
            "event_id",
            "session_id",
            "turn_id",
            "event_type",
            "ingest_channel",
            "raw_tool",
            "command_sig",
            "summary",
            "payload_json",
            "timestamp_ms",
            "duration_ms",
        ],
    ),
    (
        "command_stats",
        &[
            "repo_id",
            "command_sig",
            "sample_count",
            "success_count",
            "p50_ms",
            "p80_ms",
            "mean_log_ms",
            "std_log_ms",
            "recent_samples_json",
            "updated_at_ms",
        ],
    ),
    (
        "prediction_snapshots",
        &[
            "snapshot_id",
            "session_id",
            "turn_id",
            "span_id",
            "scope",
            "bucket_level",
            "confidence",
            "elapsed_ms",
            "pred_p50_ms",
            "pred_p80_ms",
            "pred_low_ms",
            "pred_high_ms",
            "reason_text",
            "actual_remaining_ms",
            "created_at_ms",
        ],
    ),
    (
        "backfill_cursors",
        &[
            "file_path",
            "inode",
            "file_size",
            "mtime_ms",
            "byte_offset",
            "last_scanned_at_ms",
        ],
    ),
];

fn same_file_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if let (Ok(ca), Ok(cb)) = (a.canonicalize(), b.canonicalize()) {
        return ca == cb;
    }
    if let (Some(fa), Some(fb), Some(pa), Some(pb)) =
        (a.file_name(), b.file_name(), a.parent(), b.parent())
    {
        if fa == fb {
            if let (Ok(cpa), Ok(cpb)) = (pa.canonicalize(), pb.canonicalize()) {
                return cpa == cpb;
            }
        }
    }
    false
}

fn validate_archive_schema(conn: &Connection) -> Result<(), StorageError> {
    let quick_check: String = conn.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    if !quick_check.eq_ignore_ascii_case("ok") {
        return Err(StorageError::InvalidArchive(format!(
            "SQLite integrity check failed: {quick_check}"
        )));
    }

    let required_tables = ["sessions", "turns", "stage_spans", "events"];
    for (table, expected_cols) in ARCHIVE_TABLE_COLUMNS {
        let exists: Option<String> = conn
            .query_row(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1",
                params![table],
                |row| row.get(0),
            )
            .optional()?;

        if exists.is_none() {
            if required_tables.contains(table) {
                return Err(StorageError::InvalidArchive(format!(
                    "missing required table `{table}`"
                )));
            }
            continue;
        }

        let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let actual_cols: BTreeSet<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<_, _>>()?;
        for col in *expected_cols {
            if !actual_cols.contains(*col) {
                return Err(StorageError::InvalidArchive(format!(
                    "table `{table}` is missing required column `{col}`"
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::CURRENT_SCHEMA_VERSION;
    use serde_json::json;
    use tempfile::tempdir;

    fn sample_event(
        id: &str,
        session_id: &str,
        event_type: EventType,
        ts: i64,
        cmd_sig: Option<&str>,
        duration_ms: Option<u64>,
        summary: &str,
    ) -> AgentEvent {
        AgentEvent {
            event_id: id.to_string(),
            schema_version: CURRENT_SCHEMA_VERSION,
            agent: AgentKind::ClaudeCode,
            host_app: HostApp::Orca,
            model: Some("claude-sonnet".into()),
            session_id: session_id.to_string(),
            parent_session_id: None,
            turn_id: Some("turn_1".into()),
            cwd: Some("/worktrees/deepdeep-feat".into()),
            repo_id: Some("bernardleex526/deepdeep".into()),
            branch: Some("feat/hud".into()),
            source_pid: Some(12345),
            event_type,
            timestamp_ms: ts,
            duration_ms,
            summary: summary.to_string(),
            raw_tool: cmd_sig.map(|_| "Bash".to_string()),
            command_sig: cmd_sig.map(str::to_string),
            plan_items: None,
            payload_json: json!({ "note": summary }),
            ingest_channel: IngestChannel::Hook,
        }
    }

    #[test]
    fn storage_events_idempotency_redaction_and_trace() {
        let mut storage = Storage::open_in_memory().unwrap();
        let base = now_utc_ms() - 60_000;

        let events = vec![
            sample_event(
                "e1",
                "sess_1",
                EventType::PromptSubmit,
                base,
                None,
                None,
                "Check secret sk-test-1234567890abcdef123456",
            ),
            sample_event(
                "e2",
                "sess_1",
                EventType::ToolStart,
                base + 5_000,
                Some("cargo test"),
                None,
                "Running cargo test",
            ),
            sample_event(
                "e3",
                "sess_1",
                EventType::ToolEnd,
                base + 25_000,
                Some("cargo test"),
                Some(20_000),
                "cargo test passed",
            ),
            sample_event(
                "e4",
                "sess_1",
                EventType::TurnStop,
                base + 30_000,
                None,
                Some(30_000),
                "Done",
            ),
        ];

        assert_eq!(storage.insert_events_batch(&events).unwrap(), 4);
        // Re-inserting same events is completely idempotent
        assert_eq!(storage.insert_events_batch(&events).unwrap(), 0);

        storage
            .upsert_turn(&TurnRecord {
                turn_id: "turn_1".into(),
                session_id: "sess_1".into(),
                turn_index: 0,
                prompt_summary: Some("Check secret".into()),
                archetype: TaskArchetype::Feature,
                complexity_factor: 1.0,
                plan_mode: "explicit".into(),
                plan_items: vec![],
                retry_rounds: 0,
                started_at_ms: base,
                ended_at_ms: Some(base + 30_000),
                duration_ms: Some(30_000),
                outcome: Some("completed".into()),
            })
            .unwrap();

        let span_id = storage
            .insert_stage_span(&StageSpanRow {
                span_id: None,
                turn_id: "turn_1".into(),
                session_id: "sess_1".into(),
                repo_id: Some("bernardleex526/deepdeep".into()),
                agent: AgentKind::ClaudeCode,
                model: Some("claude-sonnet".into()),
                archetype: TaskArchetype::Feature,
                stage_kind: StageKind::Verifying,
                stage_label: "Verifying".into(),
                step_index: Some(0),
                retry_round: 0,
                started_at_ms: base + 5_000,
                ended_at_ms: Some(base + 25_000),
                duration_ms: Some(20_000),
                tool_count: 1,
                fail_count: 0,
            })
            .unwrap();
        assert!(span_id > 0);

        let snap_id = storage
            .insert_prediction_snapshot(&PredictionSnapshotRecord {
                snapshot_id: 0,
                session_id: "sess_1".into(),
                turn_id: "turn_1".into(),
                span_id: Some(span_id),
                scope: "stage".into(),
                bucket_level: BucketLevel::L1,
                confidence: ConfidenceLevel::High,
                elapsed_ms: 5_000,
                pred_p50_ms: 14_000,
                pred_p80_ms: 20_000,
                pred_low_ms: 10_000,
                pred_high_ms: 24_000,
                reason_text: "Running cargo test".into(),
                actual_remaining_ms: None,
                created_at_ms: base + 10_000,
            })
            .unwrap();
        assert!(snap_id > 0);

        let updated = storage
            .backfill_prediction_actuals("turn_1", "stage", Some(span_id), base + 25_000)
            .unwrap();
        assert_eq!(updated, 1);

        let trace = storage.get_session_trace("sess_1").unwrap().unwrap();
        assert_eq!(trace.events.len(), 4);
        assert!(!trace.events[0].summary.contains("sk-test-"));
        assert!(trace.events[0].summary.contains("[REDACTED]"));
        assert_eq!(trace.turns.len(), 1);
        assert_eq!(trace.stage_spans.len(), 1);
        assert_eq!(trace.predictions.len(), 1);
        assert_eq!(trace.predictions[0].actual_remaining_ms, Some(15_000));

        let analytics = storage.get_analytics(&AnalyticsFilter::default()).unwrap();
        assert_eq!(analytics.total_sessions, 1);
        assert_eq!(analytics.total_turns, 1);
        assert_eq!(analytics.overall_mae_ms, 1_000); // |14_000 - 15_000|
        assert!((analytics.overall_p80_coverage - 1.0).abs() < 1e-6);
        assert_eq!(analytics.stage_breakdown.len(), 1);
        assert_eq!(analytics.slowest_commands.len(), 1);
        assert_eq!(analytics.slowest_commands[0].command_sig, "cargo test");

        let paged = storage
            .list_history_sessions(&HistoryQuery {
                search: Some("feat/hud".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(paged.total, 1);
        assert_eq!(paged.items[0].session_id, "sess_1");

        let retrain = storage.retrain_baseline().unwrap();
        assert_eq!(retrain.sessions_processed, 1);
        assert_eq!(retrain.buckets_updated, 1);
        assert_eq!(retrain.commands_updated, 2); // repo-specific + __global__
    }

    #[test]
    fn storage_cursors_export_import_and_prune() {
        let dir = tempdir().unwrap();
        let db1_path = dir.path().join("primary.db");
        let export_path = dir.path().join("backup.db");
        let db2_path = dir.path().join("restored.db");

        let mut db1 = Storage::open(&db1_path).unwrap();
        let old_ts = now_utc_ms() - 120 * 86_400_000;
        let fresh_ts = now_utc_ms() - 5_000;

        db1.insert_events_batch(&[
            sample_event("old1", "sess_old", EventType::PromptSubmit, old_ts, None, None, "old"),
            sample_event(
                "new1",
                "sess_new",
                EventType::PromptSubmit,
                fresh_ts,
                None,
                None,
                "fresh",
            ),
        ])
        .unwrap();

        let cursor = BackfillCursor {
            file_path: "/tmp/a.jsonl".into(),
            inode: Some(99),
            file_size: 4096,
            mtime_ms: fresh_ts,
            byte_offset: 2048,
            last_scanned_at_ms: fresh_ts,
        };
        db1.upsert_cursor(&cursor).unwrap();
        assert_eq!(db1.get_cursor("/tmp/a.jsonl").unwrap(), Some(cursor));

        let exported = db1.export_archive(&export_path).unwrap();
        assert!(exported.ok);
        assert!(exported.bytes > 0);
        assert!(db1.db_size_bytes() > 0);

        let mut db2 = Storage::open(&db2_path).unwrap();
        let imported = db2.import_archive(&export_path).unwrap();
        assert!(imported.ok);

        let history = db2.list_history_sessions(&HistoryQuery::default()).unwrap();
        assert_eq!(history.total, 2);

        let pruned = db2.prune_old_events(30).unwrap();
        assert_eq!(pruned, 1);
        assert_eq!(db2.get_session_trace("sess_old").unwrap().unwrap().events.len(), 0);
        assert_eq!(db2.get_session_trace("sess_new").unwrap().unwrap().events.len(), 1);

        // Importing a SQLite DB missing DeepDeep schema tables is rejected cleanly
        let bogus_db = dir.path().join("not_deepdeep.db");
        let bogus_conn = Connection::open(&bogus_db).unwrap();
        bogus_conn
            .execute("CREATE TABLE other (id INTEGER)", [])
            .unwrap();
        drop(bogus_conn);
        assert!(matches!(
            db2.import_archive(&bogus_db),
            Err(StorageError::InvalidArchive(_))
        ));
    }

    #[test]
    fn storage_ingests_orca_worktree_http_fixture_and_aggregates_commands() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/orca/http_events_worktree.json");
        let raw = fs::read_to_string(&fixture).unwrap();
        let events = crate::adapters::generic_http::parse_http_events_batch(&raw, true).unwrap();

        let mut storage = Storage::open_in_memory().unwrap();
        assert_eq!(storage.insert_events_batch(&events).unwrap(), 24);

        let paged = storage
            .list_history_sessions(&HistoryQuery {
                repo_id: Some("bernardleex526/deepdeep".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(paged.total, 3);

        let report = storage
            .get_analytics(&AnalyticsFilter {
                repo_id: Some("bernardleex526/deepdeep".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(report.total_sessions, 3);
        assert_eq!(report.slowest_commands.len(), 3);
        // Slowest command in the Orca fixture is `cargo test` (19500 ms)
        assert_eq!(report.slowest_commands[0].command_sig, "cargo test");
        assert_eq!(report.slowest_commands[0].p50_ms, 19_500);

        let retrain = storage.retrain_baseline().unwrap();
        assert_eq!(retrain.sessions_processed, 3);
        assert!(retrain.commands_updated >= 6); // 3 commands x (repo + __global__)
    }

    #[test]
    fn storage_archive_guards_and_prompt_title_override() {
        let dir = tempdir().unwrap();
        let live_path = dir.path().join("live.db");
        let mut storage = Storage::open(&live_path).unwrap();
        let base = now_utc_ms() - 10_000;

        // SessionStart placeholder followed by PromptSubmit must adopt the real PromptSubmit title
        storage
            .insert_events_batch(&[
                sample_event(
                    "s1",
                    "sess_title",
                    EventType::SessionStart,
                    base,
                    None,
                    None,
                    "Codex session started",
                ),
                sample_event(
                    "s2",
                    "sess_title",
                    EventType::PromptSubmit,
                    base + 1_000,
                    None,
                    None,
                    "Refactor authentication middleware",
                ),
            ])
            .unwrap();
        let trace = storage.get_session_trace("sess_title").unwrap().unwrap();
        assert_eq!(trace.session.title, "Refactor authentication middleware");

        // Self-export and self-import must be rejected without touching the live database
        assert!(matches!(
            storage.export_archive(&live_path),
            Err(StorageError::InvalidArchive(_))
        ));
        assert!(matches!(
            storage.import_archive(&live_path),
            Err(StorageError::InvalidArchive(_))
        ));
        assert!(live_path.is_file());
        assert_eq!(
            storage.get_session_trace("sess_title").unwrap().unwrap().events.len(),
            2
        );

        // Archive with required table names but missing required columns must be rejected
        let bad_cols_db = dir.path().join("bad_cols.db");
        let conn = Connection::open(&bad_cols_db).unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (session_id TEXT);
             CREATE TABLE turns (turn_id TEXT);
             CREATE TABLE stage_spans (span_id INTEGER);
             CREATE TABLE events (event_id TEXT);",
        )
        .unwrap();
        drop(conn);
        assert!(matches!(
            storage.import_archive(&bad_cols_db),
            Err(StorageError::InvalidArchive(_))
        ));
    }
}
