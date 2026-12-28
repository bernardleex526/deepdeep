use rusqlite::Connection;

use crate::event::now_utc_ms;
use crate::storage::StorageError;

/// Latest SQLite schema migration version.
pub const CURRENT_SCHEMA_VERSION: i64 = 1;

const MIGRATION_V1_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS sessions (
    session_id          TEXT PRIMARY KEY,
    parent_session_id   TEXT,
    agent               TEXT NOT NULL,
    host_app            TEXT NOT NULL,
    model               TEXT,
    repo_id             TEXT,
    cwd                 TEXT,
    branch              TEXT,
    title               TEXT,
    source_path         TEXT,
    source_pid          INTEGER,
    status              TEXT NOT NULL,
    started_at_ms       INTEGER NOT NULL,
    last_event_at_ms    INTEGER NOT NULL,
    ended_at_ms         INTEGER,
    is_backfilled       INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS turns (
    turn_id             TEXT PRIMARY KEY,
    session_id          TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    turn_index          INTEGER NOT NULL,
    prompt_summary      TEXT,
    archetype           TEXT NOT NULL DEFAULT 'unknown',
    complexity_factor   REAL NOT NULL DEFAULT 1.0,
    plan_mode           TEXT NOT NULL DEFAULT 'implicit',
    plan_snapshot_json  TEXT,
    retry_rounds        INTEGER NOT NULL DEFAULT 0,
    started_at_ms       INTEGER NOT NULL,
    ended_at_ms         INTEGER,
    duration_ms         INTEGER,
    outcome             TEXT
);

CREATE TABLE IF NOT EXISTS stage_spans (
    span_id             INTEGER PRIMARY KEY AUTOINCREMENT,
    turn_id             TEXT NOT NULL REFERENCES turns(turn_id) ON DELETE CASCADE,
    session_id          TEXT NOT NULL,
    repo_id             TEXT,
    agent               TEXT NOT NULL,
    model               TEXT,
    archetype           TEXT NOT NULL,
    stage_kind          TEXT NOT NULL,
    stage_label         TEXT NOT NULL,
    step_index          INTEGER,
    retry_round         INTEGER NOT NULL DEFAULT 0,
    started_at_ms       INTEGER NOT NULL,
    ended_at_ms         INTEGER,
    duration_ms         INTEGER,
    tool_count          INTEGER NOT NULL DEFAULT 0,
    fail_count          INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS events (
    event_id            TEXT PRIMARY KEY,
    session_id          TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
    turn_id             TEXT,
    event_type          TEXT NOT NULL,
    ingest_channel      TEXT NOT NULL,
    raw_tool            TEXT,
    command_sig         TEXT,
    summary             TEXT NOT NULL,
    payload_json        TEXT NOT NULL,
    timestamp_ms        INTEGER NOT NULL,
    duration_ms         INTEGER
);

CREATE TABLE IF NOT EXISTS command_stats (
    repo_id             TEXT NOT NULL,
    command_sig         TEXT NOT NULL,
    sample_count        INTEGER NOT NULL DEFAULT 0,
    success_count       INTEGER NOT NULL DEFAULT 0,
    p50_ms              INTEGER,
    p80_ms              INTEGER,
    mean_log_ms         REAL,
    std_log_ms          REAL,
    recent_samples_json TEXT NOT NULL,
    updated_at_ms       INTEGER NOT NULL,
    PRIMARY KEY (repo_id, command_sig)
);

CREATE TABLE IF NOT EXISTS prediction_snapshots (
    snapshot_id         INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id          TEXT NOT NULL,
    turn_id             TEXT NOT NULL,
    span_id             INTEGER,
    scope               TEXT NOT NULL,
    bucket_level        TEXT NOT NULL,
    confidence          TEXT NOT NULL,
    elapsed_ms          INTEGER NOT NULL,
    pred_p50_ms         INTEGER NOT NULL,
    pred_p80_ms         INTEGER NOT NULL,
    pred_low_ms         INTEGER NOT NULL,
    pred_high_ms        INTEGER NOT NULL,
    reason_text         TEXT NOT NULL,
    actual_remaining_ms INTEGER,
    created_at_ms       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS backfill_cursors (
    file_path           TEXT PRIMARY KEY,
    inode               INTEGER,
    file_size           INTEGER NOT NULL,
    mtime_ms            INTEGER NOT NULL,
    byte_offset         INTEGER NOT NULL,
    last_scanned_at_ms  INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_events_session_ts
    ON events(session_id, timestamp_ms);
CREATE INDEX IF NOT EXISTS idx_spans_bucket
    ON stage_spans(repo_id, agent, model, archetype, stage_kind, started_at_ms);
CREATE INDEX IF NOT EXISTS idx_snapshots_turn
    ON prediction_snapshots(turn_id, scope);
CREATE INDEX IF NOT EXISTS idx_sessions_started
    ON sessions(started_at_ms DESC);
"#;

/// Configures WAL mode, normal sync, busy timeout, and foreign keys on a SQLite connection.
pub fn configure_pragmas(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )?;
    Ok(())
}

/// Applies all pending versioned SQLite schema migrations idempotently.
pub fn run_migrations(conn: &Connection) -> Result<i64, StorageError> {
    configure_pragmas(conn)?;

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version       INTEGER PRIMARY KEY,
            applied_at_ms INTEGER NOT NULL
        );",
    )?;

    let current: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?;

    if current < 1 {
        conn.execute_batch(MIGRATION_V1_SQL)?;
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
            rusqlite::params![1i64, now_utc_ms()],
        )?;
    }

    let final_version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;
    Ok(final_version)
}
