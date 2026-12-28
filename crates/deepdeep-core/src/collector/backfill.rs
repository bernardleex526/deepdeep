//! Low-priority startup historical backfill scanner (DESIGN.md Section 3.3).
//!
//! Scans known Claude Code, Codex, and Antigravity transcript directories while:
//! - Respecting `backfill_cursors` for incremental/idempotent resume
//! - Capping scan age (`max_age_days`) and session file count (`max_sessions`)
//! - Deduplicating Codex active vs `archived_sessions/` rollouts by canonical rollout ID
//! - Marking imported sessions `is_backfilled = 1` without triggering live HUD alerts

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::adapters::antigravity::AntigravityAdapter;
use crate::adapters::claude_code::ClaudeCodeAdapter;
use crate::adapters::codex::{extract_codex_rollout_id, CodexAdapter, CodexParser};
use crate::adapters::{ParseContext, TranscriptAdapter};
use crate::collector::correlator::correlate_event;
use crate::collector::watcher::{file_inode, read_file_lines_bounded};
use crate::collector::CollectorError;
use crate::event::{now_utc_ms, AgentKind};
use crate::storage::{BackfillCursor, Storage};
use crate::types::BackfillProgress;

/// Configuration for cold-start historical transcript backfilling.
#[derive(Debug, Clone)]
pub struct BackfillConfig {
    pub claude_roots: Vec<PathBuf>,
    pub codex_roots: Vec<PathBuf>,
    pub antigravity_roots: Vec<PathBuf>,
    pub max_age_days: u32,
    pub max_sessions: u32,
    pub redact_secrets: bool,
}

impl Default for BackfillConfig {
    fn default() -> Self {
        Self::discover_default()
    }
}

impl BackfillConfig {
    /// Builds default ecosystem transcript search roots for the current user's home directory.
    pub fn discover_default() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let codex_home = env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"));

        Self {
            claude_roots: vec![home.join(".claude").join("projects")],
            codex_roots: vec![
                codex_home.join("sessions"),
                codex_home.join("archived_sessions"),
            ],
            antigravity_roots: vec![
                home.join(".gemini").join("antigravity-cli").join("brain"),
                home.join(".gemini").join("antigravity").join("brain"),
                home.join(".gemini").join("antigravity-ide").join("brain"),
                home.join(".gemini").join("jetski").join("brain"),
            ],
            max_age_days: 90,
            max_sessions: 500,
            redact_secrets: true,
        }
    }
}

#[derive(Debug, Clone)]
struct CandidateFile {
    path: PathBuf,
    agent: AgentKind,
    mtime_ms: i64,
    file_size: u64,
    inode: Option<u64>,
    is_archived: bool,
}

/// Runs low-priority cold-start backfill across configured ecosystem roots, persisting
/// parsed history into `storage` with `is_backfilled = 1` and invoking `on_progress` after
/// each processed file.
pub fn run_backfill<F>(
    config: &BackfillConfig,
    storage: &mut Storage,
    mut on_progress: F,
) -> Result<BackfillProgress, CollectorError>
where
    F: FnMut(BackfillProgress),
{
    let now_ms = now_utc_ms();
    let cutoff_ms = if config.max_age_days > 0 {
        Some(now_ms - (config.max_age_days as i64) * 86_400_000)
    } else {
        None
    };

    let mut candidates = Vec::new();
    for root in &config.claude_roots {
        collect_jsonl_files(root, AgentKind::ClaudeCode, cutoff_ms, &mut candidates);
    }
    for root in &config.codex_roots {
        collect_jsonl_files(root, AgentKind::Codex, cutoff_ms, &mut candidates);
    }
    for root in &config.antigravity_roots {
        collect_jsonl_files(root, AgentKind::Antigravity, cutoff_ms, &mut candidates);
    }

    // Prefer non-archived files over archived duplicates, then newest mtime first.
    candidates.sort_by(|a, b| {
        a.is_archived
            .cmp(&b.is_archived)
            .then_with(|| b.mtime_ms.cmp(&a.mtime_ms))
            .then_with(|| a.path.cmp(&b.path))
    });

    if config.max_sessions > 0 && candidates.len() > config.max_sessions as usize {
        candidates.truncate(config.max_sessions as usize);
    }

    let total_files = candidates.len() as u64;
    let mut scanned_files: u64 = 0;
    let mut imported_session_ids: HashSet<String> = HashSet::new();
    let mut seen_codex_rollout_ids: HashSet<String> = HashSet::new();

    let claude_adapter = ClaudeCodeAdapter::new();
    let codex_adapter = CodexAdapter::new();
    let antigravity_adapter = AntigravityAdapter::new();

    on_progress(BackfillProgress {
        scanned_files: 0,
        total_files,
        imported_sessions: 0,
        in_progress: total_files > 0,
        current_agent: candidates.first().map(|c| c.agent.clone()),
    });

    for candidate in candidates {
        let path_str = candidate.path.to_string_lossy().into_owned();
        let existing_cursor = storage.get_cursor(&path_str)?;

        // Skip unchanged already-scanned files immediately.
        if let Some(cursor) = &existing_cursor {
            let same_inode = cursor.inode.is_none()
                || candidate.inode.is_none()
                || cursor.inode == candidate.inode;
            if same_inode
                && cursor.file_size == candidate.file_size
                && cursor.mtime_ms == candidate.mtime_ms
                && cursor.byte_offset >= candidate.file_size
            {
                if candidate.agent == AgentKind::Codex {
                    if let Some(rollout_id) = extract_codex_rollout_id(&candidate.path) {
                        seen_codex_rollout_ids.insert(rollout_id);
                    }
                }
                scanned_files += 1;
                on_progress(BackfillProgress {
                    scanned_files,
                    total_files,
                    imported_sessions: imported_session_ids.len() as u64,
                    in_progress: scanned_files < total_files,
                    current_agent: Some(candidate.agent.clone()),
                });
                continue;
            }
        }

        // Deduplicate Codex active vs archived rollouts by canonical rollout ID.
        if candidate.agent == AgentKind::Codex {
            if let Some(rollout_id) = extract_codex_rollout_id(&candidate.path) {
                if !seen_codex_rollout_ids.insert(rollout_id) {
                    storage.upsert_cursor(&BackfillCursor {
                        file_path: path_str,
                        inode: candidate.inode,
                        file_size: candidate.file_size,
                        mtime_ms: candidate.mtime_ms,
                        byte_offset: candidate.file_size,
                        last_scanned_at_ms: now_utc_ms(),
                    })?;
                    scanned_files += 1;
                    on_progress(BackfillProgress {
                        scanned_files,
                        total_files,
                        imported_sessions: imported_session_ids.len() as u64,
                        in_progress: scanned_files < total_files,
                        current_agent: Some(candidate.agent.clone()),
                    });
                    continue;
                }
            }
        }

        let start_offset = existing_cursor
            .as_ref()
            .filter(|c| {
                (c.inode.is_none() || candidate.inode.is_none() || c.inode == candidate.inode)
                    && candidate.file_size >= c.byte_offset
            })
            .map(|c| c.byte_offset)
            .unwrap_or(0);

        let (lines, new_offset) = match read_file_lines_bounded(&candidate.path, start_offset) {
            Ok(res) => res,
            Err(_) => {
                scanned_files += 1;
                continue;
            }
        };

        if !lines.is_empty() {
            let default_session_id = if candidate.agent == AgentKind::Codex {
                extract_codex_rollout_id(&candidate.path).or_else(|| {
                    candidate
                        .path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(str::to_string)
                })
            } else {
                candidate
                    .path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(str::to_string)
            };
            let ctx = ParseContext {
                source_path: Some(candidate.path.clone()),
                default_session_id,
                host_app_hint: None,
                redact_secrets: config.redact_secrets,
            };
            let joined = lines.join("\n");
            let mut events = match candidate.agent {
                AgentKind::ClaudeCode => claude_adapter.parse_lines(&joined, &ctx),
                AgentKind::Codex if start_offset > 0 => {
                    let mut parser = CodexParser::new();
                    parser.seed_from_file_header(&candidate.path, &ctx);
                    let mut out = Vec::new();
                    for line in &lines {
                        if !line.trim().is_empty() {
                            out.extend(parser.parse_line(line, &ctx));
                        }
                    }
                    out
                }
                AgentKind::Codex => codex_adapter.parse_lines(&joined, &ctx),
                AgentKind::Antigravity => antigravity_adapter.parse_lines(&joined, &ctx),
                _ => Vec::new(),
            };

            for ev in &mut events {
                correlate_event(ev);
            }

            if !events.is_empty() {
                let inserted = storage.insert_events_batch_with_options(
                    &events,
                    true,
                    Some(&path_str),
                )?;
                if inserted > 0 {
                    for ev in &events {
                        imported_session_ids.insert(ev.session_id.clone());
                    }
                }
            }
        }

        storage.upsert_cursor(&BackfillCursor {
            file_path: path_str,
            inode: candidate.inode,
            file_size: candidate.file_size,
            mtime_ms: candidate.mtime_ms,
            byte_offset: new_offset,
            last_scanned_at_ms: now_utc_ms(),
        })?;

        scanned_files += 1;
        on_progress(BackfillProgress {
            scanned_files,
            total_files,
            imported_sessions: imported_session_ids.len() as u64,
            in_progress: scanned_files < total_files,
            current_agent: Some(candidate.agent.clone()),
        });

        // Cooperative yield so startup backfill never starves foreground HUD/UI work.
        std::thread::yield_now();
    }

    let final_progress = BackfillProgress {
        scanned_files,
        total_files,
        imported_sessions: imported_session_ids.len() as u64,
        in_progress: false,
        current_agent: None,
    };
    on_progress(final_progress.clone());
    Ok(final_progress)
}

fn collect_jsonl_files(
    dir: &Path,
    agent: AgentKind,
    cutoff_ms: Option<i64>,
    out: &mut Vec<CandidateFile>,
) {
    if !dir.exists() {
        return;
    }

    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if !is_candidate_transcript(&path, &agent) {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            if let Some(cutoff) = cutoff_ms {
                if mtime_ms < cutoff {
                    continue;
                }
            }
            let path_lower = path.to_string_lossy().to_ascii_lowercase();
            let is_archived = path_lower.contains("archived");

            out.push(CandidateFile {
                path,
                agent: agent.clone(),
                mtime_ms,
                file_size: meta.len(),
                inode: file_inode(&meta),
                is_archived,
            });
        }
    }
}

fn is_candidate_transcript(path: &Path, agent: &AgentKind) -> bool {
    let ext_is_jsonl = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"));
    if !ext_is_jsonl {
        return false;
    }
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    match agent {
        AgentKind::Codex => file_name != "session_index.jsonl",
        AgentKind::Antigravity => {
            file_name == "transcript.jsonl" || file_name == "transcript_full.jsonl"
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::HistoryQuery;
    use tempfile::tempdir;

    fn fixture_path(rel: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(rel)
    }

    #[test]
    fn backfill_scans_all_ecosystems_dedups_codex_and_resumes_via_cursors() {
        let dir = tempdir().unwrap();
        let claude_root = dir.path().join("claude_projects/deepdeep");
        let codex_active = dir.path().join("codex/sessions/2026/12/26");
        let codex_archived = dir.path().join("codex/archived_sessions");
        let ag_root = dir.path().join("antigravity/brain/ag-conv/.system_generated/logs");

        fs::create_dir_all(&claude_root).unwrap();
        fs::create_dir_all(&codex_active).unwrap();
        fs::create_dir_all(&codex_archived).unwrap();
        fs::create_dir_all(&ag_root).unwrap();

        fs::copy(
            fixture_path("claude_code/explicit_plan_session.jsonl"),
            claude_root.join("explicit_plan_session.jsonl"),
        )
        .unwrap();
        fs::copy(
            fixture_path("claude_code/malformed_and_huge_lines.jsonl"),
            claude_root.join("malformed_and_huge_lines.jsonl"),
        )
        .unwrap();
        fs::copy(
            fixture_path("codex/rollout-2026-12-26T09-10-00-abc123.jsonl"),
            codex_active.join("rollout-2026-12-26T09-10-00-abc123.jsonl"),
        )
        .unwrap();
        fs::copy(
            fixture_path("codex/archived_rollout_dup.jsonl"),
            codex_archived.join("archived_rollout_dup.jsonl"),
        )
        .unwrap();
        fs::copy(
            fixture_path("codex/session_index.jsonl"),
            dir.path().join("codex/session_index.jsonl"),
        )
        .unwrap();
        fs::copy(
            fixture_path("antigravity/transcript.jsonl"),
            ag_root.join("transcript.jsonl"),
        )
        .unwrap();

        let config = BackfillConfig {
            claude_roots: vec![dir.path().join("claude_projects")],
            codex_roots: vec![dir.path().join("codex")],
            antigravity_roots: vec![dir.path().join("antigravity")],
            max_age_days: 90,
            max_sessions: 500,
            redact_secrets: true,
        };

        let mut storage = Storage::open_in_memory().unwrap();
        let mut updates = Vec::new();
        let progress = run_backfill(&config, &mut storage, |p| updates.push(p)).unwrap();

        // 5 candidate jsonl files (2 claude + 2 codex + 1 antigravity; session_index excluded)
        assert_eq!(progress.total_files, 5);
        assert_eq!(progress.scanned_files, 5);
        // Deduplicated codex active + archived collapse into 1 -> 4 unique sessions total!
        assert_eq!(progress.imported_sessions, 4);
        assert!(!progress.in_progress);
        assert!(!updates.is_empty());

        let paged = storage
            .list_history_sessions(&HistoryQuery::default())
            .unwrap();
        assert_eq!(paged.total, 4);
        assert!(paged.items.iter().all(|s| s.is_backfilled));

        // Codex rollout has exactly 16 events (zero duplicates from archived copy!)
        let codex_trace = storage
            .get_session_trace("019403aa-1234-7000-8000-000000abc123")
            .unwrap()
            .unwrap();
        assert_eq!(codex_trace.events.len(), 16);

        // Claude secret was scrubbed before hitting SQLite
        let cc_trace = storage
            .get_session_trace("cc-sess-019403a1-7c2b-7d30")
            .unwrap()
            .unwrap();
        assert!(cc_trace
            .events
            .iter()
            .all(|e| !e.summary.contains("sk-test-") && !e.payload_json.to_string().contains("sk-test-")));

        // Second backfill run skips all unchanged files via backfill_cursors
        let second = run_backfill(&config, &mut storage, |_| {}).unwrap();
        assert_eq!(second.scanned_files, 5);
        assert_eq!(second.imported_sessions, 0);
    }

    #[test]
    fn backfill_resumes_grown_codex_rollout_without_splitting_session() {
        use std::io::Write;
        let dir = tempdir().unwrap();
        let codex_dir = dir.path().join("codex/sessions/2026/12/26");
        fs::create_dir_all(&codex_dir).unwrap();
        let rollout_path = codex_dir.join("rollout-2026-12-26T09-10-00-abc123.jsonl");

        let full_raw =
            fs::read_to_string(fixture_path("codex/rollout-2026-12-26T09-10-00-abc123.jsonl"))
                .unwrap();
        let all_lines: Vec<&str> = full_raw.lines().collect();
        let split_at = 6;

        // First backfill: initial prefix (lines 0..6)
        {
            let mut f = fs::File::create(&rollout_path).unwrap();
            for line in &all_lines[..split_at] {
                writeln!(f, "{line}").unwrap();
            }
        }

        let config = BackfillConfig {
            claude_roots: vec![],
            codex_roots: vec![dir.path().join("codex")],
            antigravity_roots: vec![],
            max_age_days: 90,
            max_sessions: 500,
            redact_secrets: true,
        };
        let mut storage = Storage::open_in_memory().unwrap();
        let first = run_backfill(&config, &mut storage, |_| {}).unwrap();
        assert_eq!(first.imported_sessions, 1);

        // Append remaining lines (6..) to the same rollout file and re-run backfill
        {
            let mut f = fs::OpenOptions::new()
                .append(true)
                .open(&rollout_path)
                .unwrap();
            for line in &all_lines[split_at..] {
                writeln!(f, "{line}").unwrap();
            }
        }
        let resumed = run_backfill(&config, &mut storage, |_| {}).unwrap();
        assert_eq!(resumed.scanned_files, 1);

        // Must remain 1 single canonical session (NOT split onto filename stem!)
        let sessions = storage
            .list_history_sessions(&HistoryQuery::default())
            .unwrap();
        assert_eq!(sessions.total, 1);
        assert_eq!(
            sessions.items[0].session_id,
            "019403aa-1234-7000-8000-000000abc123"
        );
        // PromptSubmit title must have overwritten "Codex session started" placeholder
        assert!(sessions.items[0].title.contains("JWT expiry"));
        let trace = storage
            .get_session_trace("019403aa-1234-7000-8000-000000abc123")
            .unwrap()
            .unwrap();
        assert_eq!(trace.events.len(), 16);
    }
}
