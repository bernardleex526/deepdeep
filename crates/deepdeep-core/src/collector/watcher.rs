//! Passive `notify`-based filesystem watcher with incremental byte-offset JSONL tailing,
//! truncation/rotation recovery, stateful per-file parser context preservation, and
//! O(1)-memory protection for oversized (> 1 MiB) lines.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tracing::{debug, warn};

use crate::adapters::{
    FileParserState, ParseContext, MAX_TRANSCRIPT_LINE_BYTES, OVERSIZED_LINE_MARKER,
};
use crate::collector::correlator::correlate_event;
use crate::collector::{CollectorConfig, CollectorError, EventSender};
use crate::event::AgentEvent;

/// Maximum buffered bytes retained in memory for an oversized single line before discarding
/// the tail up to `\n`.
const OVERSIZED_BUFFER_CAP: usize = 8192;

/// Tracks byte-offset tailing progress and retained cross-line adapter state for one JSONL file.
#[derive(Debug, Default)]
pub struct FileTailState {
    pub byte_offset: u64,
    pub inode: Option<u64>,
    pub partial_line: Vec<u8>,
    pub partial_oversized: bool,
    pub partial_original_len: usize,
    pub parser: Option<FileParserState>,
}

/// Reads newly appended complete newline-terminated lines from `path` starting at `state.byte_offset`.
///
/// Handles file truncation, rotation (inode change), partial flushes (lines without trailing `\n`),
/// and multi-megabyte single lines (immediately truncating and shrinking to 8 KiB on overrun).
pub fn read_incremental_lines(
    path: &Path,
    state: &mut FileTailState,
) -> Result<Vec<String>, CollectorError> {
    let meta = fs::metadata(path)?;
    let file_len = meta.len();
    let inode = file_inode(&meta);

    // Detect truncation or file rotation (inode changed or file shrank).
    let rotated = match (state.inode, inode) {
        (Some(prev), Some(curr)) if prev != curr => true,
        _ => file_len < state.byte_offset,
    };
    if rotated {
        state.byte_offset = 0;
        state.partial_line.clear();
        state.partial_oversized = false;
        state.partial_original_len = 0;
        state.parser = None;
    }
    state.inode = inode;

    if file_len == state.byte_offset {
        return Ok(Vec::new());
    }

    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(state.byte_offset))?;
    let mut reader = BufReader::new(file);
    let mut lines = Vec::new();

    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        let consumed = chunk.len();

        let mut start = 0usize;
        while start < consumed {
            if let Some(rel_nl) = chunk[start..consumed].iter().position(|&b| b == b'\n') {
                let end = start + rel_nl;
                append_bounded(state, &chunk[start..end]);

                let line = finish_line(state);
                if !line.is_empty() {
                    lines.push(line);
                }
                start = end + 1;
            } else {
                append_bounded(state, &chunk[start..consumed]);
                start = consumed;
            }
        }

        reader.consume(consumed);
        state.byte_offset = state.byte_offset.saturating_add(consumed as u64);
    }

    Ok(lines)
}

/// Reads all lines (including a final line lacking a trailing newline) from `path` starting at
/// `start_offset`, returning `(lines, new_byte_offset)` with bounded memory on oversized lines.
pub fn read_file_lines_bounded(
    path: &Path,
    start_offset: u64,
) -> Result<(Vec<String>, u64), CollectorError> {
    let mut state = FileTailState {
        byte_offset: start_offset,
        inode: fs::metadata(path).ok().and_then(|m| file_inode(&m)),
        ..Default::default()
    };
    let mut lines = read_incremental_lines(path, &mut state)?;
    if !state.partial_line.is_empty() {
        let trailing = finish_line(&mut state);
        if !trailing.is_empty() {
            lines.push(trailing);
        }
    }
    Ok((lines, state.byte_offset))
}

fn append_bounded(state: &mut FileTailState, slice: &[u8]) {
    state.partial_original_len = state.partial_original_len.saturating_add(slice.len());
    if !state.partial_oversized && state.partial_original_len > MAX_TRANSCRIPT_LINE_BYTES {
        state.partial_oversized = true;
        state.partial_line.truncate(OVERSIZED_BUFFER_CAP);
        state.partial_line.shrink_to(OVERSIZED_BUFFER_CAP);
    }

    let cap = if state.partial_oversized {
        OVERSIZED_BUFFER_CAP
    } else {
        MAX_TRANSCRIPT_LINE_BYTES + 1
    };

    if state.partial_line.len() < cap {
        let remaining = cap - state.partial_line.len();
        let take = remaining.min(slice.len());
        state.partial_line.extend_from_slice(&slice[..take]);
    }
}

fn finish_line(state: &mut FileTailState) -> String {
    let mut bytes = std::mem::take(&mut state.partial_line);
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    let oversized = state.partial_oversized;
    let original_len = state.partial_original_len;
    state.partial_oversized = false;
    state.partial_original_len = 0;

    let text = String::from_utf8_lossy(&bytes).into_owned();
    if oversized {
        format!("{OVERSIZED_LINE_MARKER}{original_len}\x1e{text}")
    } else {
        text
    }
}

pub(crate) fn file_inode(meta: &fs::Metadata) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(meta.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// Passive filesystem watcher tailing known agent transcript JSONL files and emitting
/// normalized [`AgentEvent`]s onto an async [`EventSender`].
pub struct TranscriptWatcher {
    watcher: RecommendedWatcher,
    states: Arc<Mutex<HashMap<PathBuf, FileTailState>>>,
    sender: EventSender,
    redact_secrets: bool,
}

impl TranscriptWatcher {
    /// Starts watching all existing `config.watch_roots` recursively.
    pub fn start(config: CollectorConfig, sender: EventSender) -> Result<Self, CollectorError> {
        let states: Arc<Mutex<HashMap<PathBuf, FileTailState>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let cb_states = Arc::clone(&states);
        let cb_sender = sender.clone();
        let redact = config.redact_secrets;

        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            match res {
                Ok(event) => {
                    if matches!(
                        event.kind,
                        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Any
                    ) {
                        for path in event.paths {
                            if !path.is_file() {
                                continue;
                            }
                            if let Ok(events) = poll_single_file(&path, &cb_states, redact) {
                                for ev in events {
                                    if cb_sender.try_send(ev).is_err() {
                                        debug!("event channel full or closed; dropping watched event");
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                Err(err) => {
                    warn!(error = %err, "transcript watcher notify error");
                }
            }
        })?;

        for root in &config.watch_roots {
            if root.exists() {
                watcher.watch(root, RecursiveMode::Recursive)?;
            }
        }

        Ok(Self {
            watcher,
            states,
            sender,
            redact_secrets: config.redact_secrets,
        })
    }

    /// Registers an additional directory or file path with the underlying OS watcher.
    pub fn watch_path(&mut self, path: &Path) -> Result<(), CollectorError> {
        if path.exists() {
            self.watcher.watch(path, RecursiveMode::Recursive)?;
        }
        Ok(())
    }

    /// Synchronously tails a single file, returning any newly parsed events and forwarding them
    /// onto the configured [`EventSender`].
    pub fn poll_file(&self, path: &Path) -> Result<Vec<AgentEvent>, CollectorError> {
        let events = poll_single_file(path, &self.states, self.redact_secrets)?;
        for ev in &events {
            let _ = self.sender.try_send(ev.clone());
        }
        Ok(events)
    }

    /// Stops watching by dropping the underlying OS watcher handle.
    pub fn stop(self) {
        drop(self.watcher);
    }
}

fn poll_single_file(
    path: &Path,
    states: &Arc<Mutex<HashMap<PathBuf, FileTailState>>>,
    redact_secrets: bool,
) -> Result<Vec<AgentEvent>, CollectorError> {
    let ctx = ParseContext {
        source_path: Some(path.to_path_buf()),
        default_session_id: path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string),
        host_app_hint: None,
        redact_secrets,
    };

    let mut events = {
        let mut map = states.lock().expect("tail state mutex poisoned");
        let entry = map.entry(path.to_path_buf()).or_default();
        let lines = read_incremental_lines(path, entry)?;
        if lines.is_empty() {
            return Ok(Vec::new());
        }
        if entry.parser.is_none() {
            entry.parser = FileParserState::for_path(path);
        }
        let Some(parser) = entry.parser.as_mut() else {
            return Ok(Vec::new());
        };
        parser.parse_lines_iter(lines.iter().map(String::as_str), &ctx)
    };

    for ev in &mut events {
        correlate_event(ev);
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::Duration;
    use tempfile::tempdir;
    use tokio::sync::mpsc;

    use crate::adapters::claude_code::ClaudeCodeAdapter;
    use crate::adapters::TranscriptAdapter;
    use crate::event::EventType;

    #[test]
    fn incremental_tail_handles_partial_append_and_truncation() {
        let dir = tempdir().unwrap();
        let claude_dir = dir.path().join(".claude/projects/demo");
        fs::create_dir_all(&claude_dir).unwrap();
        let log_path = claude_dir.join("session.jsonl");

        let line1 = r#"{"type":"user","uuid":"u1","sessionId":"s1","timestamp":"2026-12-26T09:00:00.000Z","message":{"role":"user","content":"Hello"}}"#;
        let line2 = r#"{"type":"system","subtype":"turn_duration","uuid":"s2","sessionId":"s1","timestamp":"2026-12-26T09:00:10.000Z","durationMs":10000}"#;

        // Write line1 + partial prefix of line2 (no trailing newline yet)
        {
            let mut f = File::create(&log_path).unwrap();
            writeln!(f, "{line1}").unwrap();
            write!(f, "{}", &line2[..25]).unwrap();
        }

        // Start watcher without watch_roots so poll_file exercises deterministic manual tailing.
        let (tx, mut rx) = mpsc::channel(32);
        let watcher = TranscriptWatcher::start(CollectorConfig::default(), tx).unwrap();

        let first = watcher.poll_file(&log_path).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].event_type, EventType::PromptSubmit);

        // Finish writing line2 with newline
        {
            let mut f = fs::OpenOptions::new().append(true).open(&log_path).unwrap();
            writeln!(f, "{}", &line2[25..]).unwrap();
        }

        let second = watcher.poll_file(&log_path).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].event_type, EventType::TurnStop);
        assert_eq!(second[0].duration_ms, Some(10_000));

        // Truncate file and write fresh line -> offset resets cleanly
        {
            let mut f = File::create(&log_path).unwrap();
            writeln!(f, "{line1}").unwrap();
        }
        let third = watcher.poll_file(&log_path).unwrap();
        assert_eq!(third.len(), 1);
        assert_eq!(third[0].event_type, EventType::PromptSubmit);

        assert_eq!(rx.try_recv().unwrap().event_type, EventType::PromptSubmit);
        assert_eq!(rx.try_recv().unwrap().event_type, EventType::TurnStop);
        assert_eq!(rx.try_recv().unwrap().event_type, EventType::PromptSubmit);
        watcher.stop();
    }

    #[test]
    fn incremental_tail_preserves_cross_poll_state_for_codex_and_claude_code() {
        let dir = tempdir().unwrap();
        let (tx, _rx) = mpsc::channel(64);
        let watcher = TranscriptWatcher::start(CollectorConfig::default(), tx).unwrap();

        // 1. Codex multi-poll: session_meta on poll 1 must carry session_id/cwd/model/call state to poll 2
        let codex_dir = dir.path().join(".codex/sessions/2026/12/26");
        fs::create_dir_all(&codex_dir).unwrap();
        let codex_path = codex_dir.join("rollout-2026-12-26T09-10-00-abc.jsonl");

        let meta_line = r#"{"timestamp":"2026-12-26T09:10:00.000Z","type":"session_meta","payload":{"id":"019403aa-live-1","cwd":"/repo/auth","model":"gpt-5-codex","git":{"branch":"fix/jwt"}}}"#;
        let call_line = r#"{"timestamp":"2026-12-26T09:10:05.000Z","type":"response_item","payload":{"type":"function_call","name":"shell_command","call_id":"c1","arguments":"{\"command\":\"pytest tests/test_auth.py\"}"}}"#;
        let out_line = r#"{"timestamp":"2026-12-26T09:10:15.000Z","type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"Exit code: 0\nWall time: 10.0 seconds"}}"#;

        {
            let mut f = File::create(&codex_path).unwrap();
            writeln!(f, "{meta_line}").unwrap();
            writeln!(f, "{call_line}").unwrap();
        }
        let poll1 = watcher.poll_file(&codex_path).unwrap();
        assert_eq!(poll1.len(), 2);
        assert_eq!(poll1[0].session_id, "019403aa-live-1");

        // Append function_call_output on poll 2
        {
            let mut f = fs::OpenOptions::new().append(true).open(&codex_path).unwrap();
            writeln!(f, "{out_line}").unwrap();
        }
        let poll2 = watcher.poll_file(&codex_path).unwrap();
        assert_eq!(poll2.len(), 1);
        assert_eq!(poll2[0].session_id, "019403aa-live-1");
        assert_eq!(poll2[0].model.as_deref(), Some("gpt-5-codex"));
        assert_eq!(poll2[0].branch.as_deref(), Some("fix/jwt"));
        assert_eq!(poll2[0].raw_tool.as_deref(), Some("shell_command"));
        assert_eq!(poll2[0].command_sig.as_deref(), Some("pytest"));
        assert_eq!(poll2[0].duration_ms, Some(10_000));

        // 2. Claude Code multi-poll: tool_use on poll 1 pairs with tool_result on poll 2
        let cc_dir = dir.path().join(".claude/projects/demo");
        fs::create_dir_all(&cc_dir).unwrap();
        let cc_path = cc_dir.join("multi_poll.jsonl");
        let tu_line = r#"{"type":"assistant","uuid":"a1","sessionId":"cc-live-1","timestamp":"2026-12-26T09:00:00.000Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"cargo test -p deepdeep-core"}}],"stop_reason":"tool_use"}}"#;
        let tr_line = r#"{"type":"user","uuid":"u2","sessionId":"cc-live-1","timestamp":"2026-12-26T09:00:12.000Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","is_error":false,"content":"ok"}]}}"#;

        {
            let mut f = File::create(&cc_path).unwrap();
            writeln!(f, "{tu_line}").unwrap();
        }
        let cc1 = watcher.poll_file(&cc_path).unwrap();
        assert_eq!(cc1.len(), 1);
        assert_eq!(cc1[0].command_sig.as_deref(), Some("cargo test"));

        {
            let mut f = fs::OpenOptions::new().append(true).open(&cc_path).unwrap();
            writeln!(f, "{tr_line}").unwrap();
        }
        let cc2 = watcher.poll_file(&cc_path).unwrap();
        assert_eq!(cc2.len(), 1);
        assert_eq!(cc2[0].event_type, EventType::ToolEnd);
        assert_eq!(cc2[0].raw_tool.as_deref(), Some("Bash"));
        assert_eq!(cc2[0].command_sig.as_deref(), Some("cargo test"));
        assert_eq!(cc2[0].duration_ms, Some(12_000));

        watcher.stop();
    }

    #[tokio::test]
    async fn live_notify_watcher_emits_appended_events_over_channel() {
        let dir = tempdir().unwrap();
        let claude_dir = dir.path().join(".claude/projects/live");
        fs::create_dir_all(&claude_dir).unwrap();
        let log_path = claude_dir.join("live_session.jsonl");
        File::create(&log_path).unwrap();

        let (tx, mut rx) = mpsc::channel(32);
        let watcher = TranscriptWatcher::start(
            CollectorConfig {
                watch_roots: vec![claude_dir.clone()],
                ..Default::default()
            },
            tx,
        )
        .unwrap();

        let line = r#"{"type":"user","uuid":"u-live","sessionId":"s-live","timestamp":"2026-12-26T09:05:00.000Z","message":{"role":"user","content":"Watch me live"}}"#;
        {
            let mut f = fs::OpenOptions::new().append(true).open(&log_path).unwrap();
            writeln!(f, "{line}").unwrap();
            f.flush().unwrap();
        }

        let received = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("timed out waiting for notify event")
            .expect("channel unexpectedly closed");
        assert_eq!(received.session_id, "s-live");
        assert_eq!(received.event_type, EventType::PromptSubmit);

        watcher.stop();
    }

    #[test]
    fn bounded_reader_truncates_oversized_fixture_line_to_8kib_and_parses_header() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/claude_code/malformed_and_huge_lines.jsonl");
        let (lines, offset) = read_file_lines_bounded(&fixture, 0).unwrap();
        assert!(offset > 1_600_000);
        // Verify oversized line itself was truncated to <= 8 KiB + short marker (never 1 MiB!)
        for line in &lines {
            assert!(
                line.len() <= OVERSIZED_BUFFER_CAP + 128,
                "oversized line retained {} bytes",
                line.len()
            );
        }
        let adapter = ClaudeCodeAdapter::new();
        let events = adapter.parse_lines(&lines.join("\n"), &ParseContext::default());
        assert_eq!(events.len(), 5);
        assert_eq!(events[2].event_type, EventType::ToolEnd);
    }
}
