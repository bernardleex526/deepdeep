# DeepDeep Test Fixtures

Sanitized, deterministic JSONL and JSON regression fixtures for `deepdeep-core` adapters, backfill deduplication, state machine transitions, command normalization, secret redaction, and multi-session Orca scheduling.

All paths, session IDs, and tokens in this directory are synthetic.

## Fixture Index

| File | Format | Lines / Items | Primary Scenarios Covered |
| :--- | :--- | ---: | :--- |
| `claude_code/explicit_plan_session.jsonl` | JSONL | 36 lines | Multi-turn Claude Code session (~3m08s), 4-step `TodoWrite` explicit plan, `Grep`/`Read` exploring, `Write`/`Edit` coding, `Bash` (`cargo test -p deepdeep-core`) failing twice consecutively (`Retrying`) then passing, `end_turn` + `turn_duration`, fake secret `sk-test-1234567890abcdef123456` redaction |
| `claude_code/malformed_and_huge_lines.jsonl` | JSONL | 11 lines | Defensive parsing: 3 malformed/truncated JSON lines, 1 blank line, 1 unknown `type` JSON object, 1 JSON array line, unknown extra fields on valid events, and 1 valid >1.5 MiB (`1,677,918` bytes) single line |
| `codex/rollout-2026-12-26T09-10-00-abc123.jsonl` | JSONL | 22 lines | Codex active rollout with `session_meta` (`id`, `cwd`, `model`, `git.branch`), `turn_context`, `task_started`, `user_message`, 3-step `update_plan`, `shell_command` (`rg`, `pytest tests/test_auth.py`), `custom_tool_call` (`apply_patch`), assistant summary, `task_complete` |
| `codex/archived_rollout_dup.jsonl` | JSONL | 22 lines | Exact archived copy of `rollout-2026-12-26T09-10-00-abc123.jsonl` sharing canonical rollout ID `019403aa-1234-7000-8000-000000abc123` for active-vs-archived deduplication |
| `codex/session_index.jsonl` | JSONL | 3 lines | Codex `session_index.jsonl` with duplicate active + archived rows for `019403aa-1234-7000-8000-000000abc123` plus 1 older distinct archived session `01940399-5678-7000-8000-000000def456` |
| `antigravity/transcript.jsonl` | JSONL | 16 lines | Antigravity transcript (`USER_INPUT`, `PLANNER_RESPONSE`, `TOOL_RESULT`) with 3-step `update_steps`, `view_file`, `replace_file_content`, `run_command` (`pnpm --filter web build`), and omitted top-level `cwd` |
| `orca/http_events_worktree.json` | JSON array | 24 events | HTTP Ingest API v1 payloads (`DESIGN.md` §3.2) for 3 parallel Orca git worktrees sharing `repo_id: "bernardleex526/deepdeep"` (`feat/hud`, `fix/eta`, `chore/ci`), including `permission_request` (`WaitingApproval`) preemption and recovery |

---

## Detailed Shapes & Expected Parsed Events

### 1. `claude_code/explicit_plan_session.jsonl`

- **Session metadata**: `sessionId = "cc-sess-019403a1-7c2b-7d30"`, `cwd = "/home/dev/workspace/deepdeep"`, `gitBranch = "feat/eta-predictor"`, `model = "claude-sonnet-4-5-20250929"`.
- **Time span**: `2026-12-26T09:00:00.000Z` → `2026-12-26T09:03:08.300Z` (`188.3s`, ~3 minutes), across 2 turns.
- **JSON shapes**:
  - User prompt: `{"type":"user","uuid","sessionId","cwd","gitBranch","timestamp","message":{"role":"user","content":"<string>"}}`
  - Assistant tool use: `{"type":"assistant",...,"message":{"role":"assistant","model","stop_reason":"tool_use","content":[{"type":"tool_use","id","name","input":{...}}]}}` (optionally preceded by a `{"type":"text","text":"..."}` block)
  - User tool result: `{"type":"user",...,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id","is_error":bool,"content":"<string>"}]}}`
  - Assistant turn summary: `{"type":"assistant",...,"message":{"role":"assistant","model","stop_reason":"end_turn","content":[{"type":"text","text":"..."}]}}`
  - Turn completion metadata: `{"type":"system","subtype":"turn_duration",...,"durationMs":<int>}`
- **Line & event breakdown (36 lines total)**:
  - **2** `PromptSubmit` (`user` string content, lines 1 and 28). Line 28 contains the fake token `sk-test-1234567890abcdef123456` — parsers/redactors must replace it with `[REDACTED]` in `summary` and `payload_json`.
  - **5** `TodoWrite` calls (`PlanUpdate`, lines 2, 8, 14, 24, 33) progressing a 4-step plan from `0/4` to `4/4` completed, each paired with a `tool_result` (lines 3, 9, 15, 25, 34).
  - **10** non-plan `tool_use` calls (`ToolStart`):
    - Exploring: `Grep` (line 4), `Read` (line 6), `Read` (line 29)
    - Coding: `Write` (line 10), `Edit` (line 12), `Edit` (line 20)
    - Verifying: `Bash` `cargo test -p deepdeep-core` ×3 (lines 16, 18, 22) + `Bash` `cargo test -p deepdeep-core redact` (line 31) — all normalize to `command_sig = "cargo test"`.
  - **10** non-plan `tool_result` lines: **8** `ToolEnd` (`is_error: false`) and **2** consecutive `ToolFail` (`is_error: true`, lines 17 and 19) that trigger `AnomalyKind::Retrying`, followed by `Edit` (line 20) and passing `Bash` (line 23).
  - **2** `AssistantText` + `TurnStop` pairs (lines 26–27 and 35–36; `stop_reason: "end_turn"` + `system`/`turn_duration`).
  - **Expected canonical events**: 34–38 events depending on whether `TodoWrite` emits `PlanUpdate` only (skipping its `tool_result`) and whether `end_turn` + `turn_duration` coalesce into one `TurnStop` per turn.

### 2. `claude_code/malformed_and_huge_lines.jsonl`

- **Session metadata**: `sessionId = "cc-sess-resilience-001"`, `cwd = "/home/dev/workspace/deepdeep"`, `gitBranch = "chore/resilience-test"`.
- **Line-by-line manifest (11 lines total)**:
  1. Valid `user` prompt with unknown top-level fields (`experimental_flag`, `future_metrics`) → `PromptSubmit`.
  2. **Malformed**: truncated JSON object mid-key (`"inp`). Must skip/count error without failing stream.
  3. **Malformed**: non-JSON garbage (`<<<PARTIAL_FLUSH_CORRUPT_LINE>>> ...`). Must skip/count error.
  4. **Blank line**: empty string. Must skip silently.
  5. Valid JSON with unknown `type: "telemetry_heartbeat_v9"` and unknown fields. Must ignore cleanly.
  6. Valid `assistant` `tool_use` (`Bash`: `"cargo build --workspace"`) with unknown nested fields (`unknown_nested`, `cache_control`) → `ToolStart` (`command_sig = "cargo build"`).
  7. **Oversized valid JSON line**: `1,677,918` bytes (`1.60 MiB` > 1.5 MiB), `user` `tool_result` for `toolu_res_bash1` (`is_error: false`). All header metadata (`type`, `uuid`, `sessionId`, `cwd`, `timestamp`, `tool_use_id`, `is_error`) sits in the first ~360 bytes so a 1 MiB line-cap reader can either skip or extract header metadata safely without unbounded memory allocation.
  8. **Malformed**: truncated JSON mid-string. Must skip/count error.
  9. Valid JSON non-object array (`[1,2,3,"unexpected_json_array_line"]`). Must ignore cleanly.
  10. Valid `assistant` final `end_turn` message with unknown field `usage_v2` → `AssistantText` / `TurnStop`.
  11. Valid `system` `turn_duration` (`32200` ms) → `TurnStop` metadata.
- **Expected counts**: `3` malformed JSON lines, `1` blank line, `2` ignorable valid JSON lines (unknown type + array), `1` oversized (>1.5 MiB) line, and `4–5` emitted canonical events (`PromptSubmit`, `ToolStart`, optional header-extracted `ToolEnd`, `AssistantText`/`TurnStop`).

### 3. `codex/rollout-2026-12-26T09-10-00-abc123.jsonl`, `archived_rollout_dup.jsonl`, & `session_index.jsonl`

- **Canonical rollout ID**: `019403aa-1234-7000-8000-000000abc123` (`cwd = "/home/dev/workspace/auth-service"`, `model = "gpt-5-codex"`, `git.branch = "fix/auth-token-expiry"`).
- **JSON shapes** (top-level `{"timestamp","type","payload":{...}}`):
  - `type: "session_meta"` → `payload.{id, cwd, model, originator, cli_version, git.branch}` (`SessionStart`).
  - `type: "turn_context"` → `payload.{cwd, model, approval_policy, sandbox_policy}` (context metadata).
  - `type: "event_msg"` → `payload.type` in `task_started`, `user_message` (`PromptSubmit`), `task_complete` (`TurnStop`).
  - `type: "response_item"`:
    - `payload.type: "function_call"` (`name`, `call_id`, JSON-stringified `arguments`): `update_plan` (`PlanUpdate` ×4 progressing 3 steps `0/3 → 3/3`), `shell_command` (`rg -n token.exp auth/middleware.py`, `pytest tests/test_auth.py` → `command_sig = "pytest"`).
    - `payload.type: "function_call_output"` (`call_id`, `output` with `Exit code: 0` and `Wall time: ...`).
    - `payload.type: "custom_tool_call"` (`name: "apply_patch"`, `call_id`, `input`: patch diff) + `custom_tool_call_output` (`call_id`, JSON-stringified `output` containing `metadata.exit_code`).
    - `payload.type: "message"` (`role: "assistant"`, `content: [{"type":"output_text","text":"..."}]`) → `AssistantText`.
- **Expected canonical events (single rollout, 22 lines)**: `1` `SessionStart`, `1` `PromptSubmit`, `4` `PlanUpdate`, `4` tool start/end pairs (`rg`, 2× `apply_patch`, `pytest`), `1` `AssistantText`, `1` `TurnStop` (total ~16 canonical events, excluding `turn_context`, `task_started`, and `update_plan` outputs).
- **Deduplication scenario**:
  - Scanning both `rollout-2026-12-26T09-10-00-abc123.jsonl` and `archived_rollout_dup.jsonl` must collapse onto **1** canonical session (`019403aa-1234-7000-8000-000000abc123`) with zero duplicated events.
  - `session_index.jsonl` contains **3** lines representing **2** distinct session IDs (latest row for `019403aa-...` marks `archived: true`, plus `01940399-...`).

### 4. `antigravity/transcript.jsonl`

- **Session metadata**: `conversation_id = "ag-conv-8841f0a2-3b1e"`, `model = "gemini-2.5-pro"`. Top-level `cwd` is intentionally absent (matching `DESIGN.md` §3.1); `Cwd = "/home/dev/workspace/deepdeep"` appears only inside `run_command` args on line 12.
- **JSON shapes** (`{"step_index","type","conversation_id","timestamp",...}`):
  - `type: "USER_INPUT"` → `user_input.text` (`PromptSubmit`).
  - `type: "PLANNER_RESPONSE"` → optional `model`, `thinking`, `tool_calls: [{"id","name","args":{...}}]`, or final `response_text` + `stop_reason: "STOP"`.
    - Tools: `update_steps` ×4 (`PlanUpdate` over 3 steps `s1..s3`), `view_file` (`Exploring`), `replace_file_content` (`Coding`), `run_command` (`CommandLine: "pnpm --filter web build"` → `Verifying`, `command_sig = "pnpm build"`).
  - `type: "TOOL_RESULT"` → `tool_call_id`, `tool_name`, `status`, `duration_ms`, optional `exit_code`, `output`.
- **Expected canonical events (16 lines)**: `1` `PromptSubmit`, `4` `PlanUpdate`, `3` `ToolStart` + `3` `ToolEnd` (`view_file`, `replace_file_content`, `run_command` with `duration_ms = 16500`), `1` `AssistantText` / `TurnStop` (total ~12–13 canonical events).

### 5. `orca/http_events_worktree.json`

- **Shape**: JSON array of 24 HTTP Ingest API v1 objects matching `DESIGN.md` §3.2 (`schema_version`, `source`, `host_app: "orca"`, `agent`, `model`, `session_id`, `parent_session_id`, `cwd`, `repo_id`, `branch`, `source_pid`, `event_type`, `timestamp_ms`, `turn_id`, optional `duration_ms`, `payload`).
- **3 parallel worktrees sharing `repo_id = "bernardleex526/deepdeep"`** (interleaved chronologically across `1798278000000`–`1798278086000` ms, 86s span):
  - `sess_orca_hud_01` (`claude_code`, `feat/hud`, `cwd = /Users/dev/worktrees/deepdeep-feat-hud`, 7 events): `Edit` → `pnpm --filter web build` (`16000` ms) → `turn_stop`.
  - `sess_orca_eta_02` (`codex`, `fix/eta`, `cwd = /Users/dev/worktrees/deepdeep-fix-eta`, 8 events): `apply_patch` → **`permission_request`** at `1798278030000` (triggers `WaitingApproval` priority `100`, preempting focus capsule) → **recovery** `tool_start` (`cargo test -p deepdeep-core`) at `1798278048000` (+18s) → `tool_end` (`19500` ms) → `turn_stop`.
  - `sess_orca_ci_03` (`claude_code`, `chore/ci`, `cwd = /Users/dev/worktrees/deepdeep-chore-ci`, 9 events): `Read` → `Edit` → `cargo check --workspace` (`11800` ms) → `turn_stop`.
