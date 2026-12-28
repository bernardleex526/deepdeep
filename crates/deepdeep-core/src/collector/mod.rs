//! Hybrid data collection: passive transcript watcher, cold-start historical backfill,
//! and process / git worktree correlator.

pub mod backfill;
pub mod correlator;
pub mod watcher;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc;

use crate::event::{AgentEvent, HostApp};
use crate::storage::StorageError;

pub use backfill::{run_backfill, BackfillConfig};
pub use correlator::{
    correlate, correlate_event, detect_host_app_for_pid, detect_host_app_from_names,
    normalize_remote_url_to_repo_id, resolve_git_worktree,
};
pub use watcher::{read_file_lines_bounded, read_incremental_lines, FileTailState, TranscriptWatcher};

/// Canonical async event bus channel sender/receiver used by collectors and HTTP ingest.
pub type EventSender = mpsc::Sender<AgentEvent>;
pub type EventReceiver = mpsc::Receiver<AgentEvent>;

#[derive(Debug, Error)]
pub enum CollectorError {
    #[error("file watcher error: {0}")]
    Notify(#[from] notify::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
}

/// Normalized git repository and worktree identity derived from a session's `cwd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct WorktreeInfo {
    pub cwd: PathBuf,
    pub repo_id: String,
    pub repo_name: String,
    pub branch: Option<String>,
    pub is_worktree: bool,
}

/// Process-tree and worktree enrichment result for an active agent session.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ProcessCorrelation {
    pub source_pid: Option<u32>,
    pub host_app: HostApp,
    pub worktree: Option<WorktreeInfo>,
}

/// Configuration for the passive transcript watcher and cold-start backfill scanner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CollectorConfig {
    pub watch_roots: Vec<PathBuf>,
    pub backfill_days: u32,
    pub backfill_max_sessions: u32,
    pub redact_secrets: bool,
}

impl Default for CollectorConfig {
    fn default() -> Self {
        Self {
            watch_roots: Vec::new(),
            backfill_days: 90,
            backfill_max_sessions: 500,
            redact_secrets: true,
        }
    }
}
