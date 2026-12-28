/**
 * DeepDeep IPC & Domain Type Contracts
 *
 * Exact snake_case TypeScript definitions aligned 1:1 with DESIGN.md Sections
 * 3.4, 4.4, 5.4, 6.2, 7.2, 8.2–8.3, 9.1–9.2 and `crates/deepdeep-core/src`
 * (`event.rs`, `types.rs`, `config.rs`, `skin.rs`).
 */

// ============================================================================
// Core Enums (event.rs & types.rs)
// ============================================================================

export type BuiltinAgentKind =
  | "claude_code"
  | "codex"
  | "antigravity"
  | "gemini_cli"
  | "open_code";

export type AgentKind = BuiltinAgentKind | { custom: string };

export type HostApp =
  | "terminal"
  | "orca"
  | "codex_desktop"
  | "antigravity_app"
  | "antigravity_ide"
  | "unknown";

export type EventType =
  | "session_start"
  | "prompt_submit"
  | "plan_update"
  | "tool_start"
  | "tool_end"
  | "tool_fail"
  | "permission_request"
  | "notification"
  | "assistant_text"
  | "turn_stop"
  | "subagent_stop"
  | "session_end";

export type IngestChannel = "transcript" | "hook" | "http_api" | "simulator";

export type PlanItemStatus =
  | "pending"
  | "in_progress"
  | "completed"
  | "skipped"
  | "failed";

export type StageKind =
  | "idle"
  | "exploring"
  | "planning"
  | "coding"
  | "verifying"
  | "summarizing"
  | "done"
  | "explicit_step";

export type StageMode = "explicit_step" | "implicit_phase";

export type SessionStatus =
  | "running"
  | "waiting"
  | "stalled"
  | "done"
  | "archived";

export type AnomalyKind = "waiting_approval" | "retrying" | "stalled";

export type TaskArchetype =
  | "qa"
  | "bugfix"
  | "feature"
  | "refactor"
  | "unknown";

export type ConfidenceLevel = "high" | "medium" | "low";

export type BucketLevel = "L1" | "L2" | "L3" | "L4" | "L5";

export type CoreMascotState =
  | "idle_sleep"
  | "exploring"
  | "planning"
  | "coding"
  | "verifying"
  | "waiting_approval"
  | "retrying_stalled"
  | "celebrating";

export type InteractionMascotState = "poked" | "dragging" | "edge_peek";

export type MascotState = CoreMascotState | InteractionMascotState;

export type HudMode = "compact" | "queue" | "detail" | "edge_peek";

export type AlertKind = "done" | "waiting_approval" | "stalled" | "retrying";

export type HookTarget = "claude_code" | "antigravity" | "codex";

export type DemoScenario =
  | "single_smooth"
  | "orca_parallel"
  | "approval_preempt"
  | "retry_overrun"
  | "stalled_recovery";

// ============================================================================
// Canonical Event & Plan Contracts (event.rs)
// ============================================================================

export interface PlanItem {
  id: string;
  label: string;
  status: PlanItemStatus;
  started_at_ms?: number | null;
  ended_at_ms?: number | null;
  elapsed_ms?: number | null;
  estimated_ms?: number | null;
  is_added_dynamically?: boolean;
}

export interface AgentEvent {
  event_id: string;
  schema_version: number;
  agent: AgentKind;
  host_app: HostApp;
  model?: string | null;
  session_id: string;
  parent_session_id?: string | null;
  turn_id?: string | null;
  cwd?: string | null;
  repo_id?: string | null;
  branch?: string | null;
  source_pid?: number | null;
  event_type: EventType;
  timestamp_ms: number;
  duration_ms?: number | null;
  summary: string;
  raw_tool?: string | null;
  command_sig?: string | null;
  plan_items?: PlanItem[] | null;
  payload_json: Record<string, unknown>;
  ingest_channel: IngestChannel;
}

// ============================================================================
// Dual-Layer Progress & HUD Snapshot Contracts (types.rs)
// ============================================================================

export interface StageProgressView {
  mode: StageMode;
  stage_kind: StageKind;
  label: string;
  step_index?: number | null;
  total_steps?: number | null;
  elapsed_ms: number;
  /** 0.0..=98.0 while active; 100.0 only on confirmed completion */
  progress_pct: number;
  eta_p50_ms: number;
  eta_p80_ms: number;
  eta_low_ms: number;
  eta_high_ms: number;
  baseline_p50_ms?: number | null;
  baseline_p80_ms?: number | null;
  is_overrun: boolean;
  overrun_ms: number;
}

export interface TurnProgressView {
  completed_units: number;
  estimated_total_units: number;
  elapsed_ms: number;
  /** 0.0..=98.0 while active; 100.0 once TurnStop is confirmed */
  progress_pct: number;
  eta_p50_ms: number;
  eta_p80_ms: number;
  eta_low_ms: number;
  eta_high_ms: number;
  pace_factor?: number | null;
}

export interface SimilarSessionRef {
  session_id: string;
  title: string;
  duration_ms: number;
  ended_at_ms: number;
  outcome: string;
}

export interface SessionProgressView {
  session_id: string;
  parent_session_id?: string | null;
  agent: AgentKind;
  host_app: HostApp;
  model?: string | null;
  repo_id?: string | null;
  repo_name?: string | null;
  cwd?: string | null;
  branch?: string | null;
  title: string;
  status: SessionStatus;
  archetype: TaskArchetype;
  anomaly?: AnomalyKind | null;
  retry_round: number;
  mascot_state: MascotState;
  priority_score: number;
  is_pinned: boolean;
  is_demo: boolean;
  active_tool?: string | null;
  active_command?: string | null;
  stage_progress: StageProgressView;
  turn_progress: TurnProgressView;
  plan_items: PlanItem[];
  confidence: ConfidenceLevel;
  bucket_level: BucketLevel;
  sample_count: number;
  reason_text: string;
  llm_diagnostic?: string | null;
  similar_sessions: SimilarSessionRef[];
  started_at_ms: number;
  last_event_at_ms: number;
  subagent_count: number;
}

export interface HudSnapshot {
  timestamp_ms: number;
  focus_session_id: string | null;
  pinned_session_id: string | null;
  mascot_state: MascotState;
  sessions: SessionProgressView[];
  active_count: number;
  demo_mode: boolean;
  demo_scenario: DemoScenario | null;
  dnd_enabled: boolean;
  muted: boolean;
  active_skin_id: string;
  hud_mode: HudMode;
}

export interface HudAlert {
  alert_id: string;
  session_id: string;
  kind: AlertKind;
  title: string;
  message: string;
  sound: string | null;
  timestamp_ms: number;
}

export interface BackfillProgress {
  scanned_files: number;
  total_files: number;
  imported_sessions: number;
  in_progress: boolean;
  current_agent?: AgentKind | null;
}

// ============================================================================
// Analytics & History Replay Contracts (types.rs)
// ============================================================================

export interface AnalyticsFilter {
  repo_id?: string | null;
  agent?: AgentKind | null;
  model?: string | null;
  /** Number of trailing days (7, 30, 90), or null/undefined for all history */
  days?: number | null;
}

export interface StageBreakdownItem {
  stage_kind: StageKind;
  avg_duration_ms: number;
  p50_duration_ms: number;
  p80_duration_ms: number;
  share_pct: number;
  sample_count: number;
}

export interface CommandLeaderboardItem {
  repo_id: string;
  command_sig: string;
  sample_count: number;
  success_rate: number;
  fail_rate: number;
  p50_ms: number;
  p80_ms: number;
}

export interface AccuracyPoint {
  date: string;
  mae_ms: number;
  p80_coverage: number;
  snapshot_count: number;
}

export interface AnalyticsReport {
  total_sessions: number;
  total_turns: number;
  overall_mae_ms: number;
  overall_p80_coverage: number;
  avg_turn_duration_ms: number;
  stage_breakdown: StageBreakdownItem[];
  slowest_commands: CommandLeaderboardItem[];
  accuracy_trend: AccuracyPoint[];
  available_repos: string[];
  available_agents: AgentKind[];
  available_models: string[];
  db_size_bytes: number;
}

export interface HistoryQuery {
  repo_id?: string | null;
  agent?: AgentKind | null;
  model?: string | null;
  search?: string | null;
  status?: SessionStatus | null;
  days?: number | null;
  page?: number;
  page_size?: number;
}

export interface SessionSummary {
  session_id: string;
  agent: AgentKind;
  host_app: HostApp;
  model?: string | null;
  repo_id?: string | null;
  branch?: string | null;
  title: string;
  status: SessionStatus;
  turn_count: number;
  retry_rounds: number;
  duration_ms: number;
  started_at_ms: number;
  ended_at_ms?: number | null;
  is_backfilled: boolean;
}

export interface PagedSessions {
  items: SessionSummary[];
  total: number;
  page: number;
  page_size: number;
}

export interface TurnRecord {
  turn_id: string;
  session_id: string;
  turn_index: number;
  prompt_summary?: string | null;
  archetype: TaskArchetype;
  complexity_factor: number;
  plan_mode: string;
  plan_items: PlanItem[];
  retry_rounds: number;
  started_at_ms: number;
  ended_at_ms?: number | null;
  duration_ms?: number | null;
  outcome?: string | null;
}

export interface StageSpanRecord {
  span_id: number;
  turn_id: string;
  session_id: string;
  stage_kind: StageKind;
  stage_label: string;
  step_index?: number | null;
  retry_round: number;
  started_at_ms: number;
  ended_at_ms?: number | null;
  duration_ms?: number | null;
  tool_count: number;
  fail_count: number;
}

export interface EventRecord {
  event_id: string;
  session_id: string;
  turn_id?: string | null;
  event_type: EventType;
  ingest_channel: IngestChannel;
  raw_tool?: string | null;
  command_sig?: string | null;
  summary: string;
  payload_json: Record<string, unknown>;
  timestamp_ms: number;
  duration_ms?: number | null;
}

export interface PredictionSnapshotRecord {
  snapshot_id: number;
  session_id: string;
  turn_id: string;
  span_id?: number | null;
  scope: string;
  bucket_level: BucketLevel;
  confidence: ConfidenceLevel;
  elapsed_ms: number;
  pred_p50_ms: number;
  pred_p80_ms: number;
  pred_low_ms: number;
  pred_high_ms: number;
  reason_text: string;
  actual_remaining_ms?: number | null;
  created_at_ms: number;
}

export interface SessionTrace {
  session: SessionSummary;
  turns: TurnRecord[];
  stage_spans: StageSpanRecord[];
  events: EventRecord[];
  predictions: PredictionSnapshotRecord[];
}

export interface RetrainSummary {
  buckets_updated: number;
  commands_updated: number;
  sessions_processed: number;
  duration_ms: number;
}

// ============================================================================
// Skin Pack Contracts (skin.rs & DESIGN.md Section 8.3)
// ============================================================================

export type SkinAssetType =
  | "svg-rig"
  | "svg_rig"
  | "spritesheet"
  | "webp"
  | "gif"
  | "apng";

export interface SkinSize {
  width: number;
  height: number;
}

export interface SkinStateAsset {
  type: SkinAssetType;
  src?: string | null;
  frame_width?: number | null;
  frame_height?: number | null;
  frames?: number | null;
  fps?: number | null;
  loop: boolean;
}

export interface SkinManifest {
  schema_version: number;
  id: string;
  name: string;
  author: string;
  version: string;
  renderer: string;
  default_size: SkinSize;
  anchor: string;
  preview?: string | null;
  states: Record<string, SkinStateAsset>;
  fallback_state: string;
  dialogues: Record<string, string[]>;
  sfx: Record<string, string>;
}

export interface SkinChangedEvent {
  skin_id: string;
  manifest: SkinManifest;
}

// ============================================================================
// Settings & System Integration Contracts (config.rs & types.rs)
// ============================================================================

export interface NotificationSettings {
  enabled: boolean;
  dnd_enabled: boolean;
  dnd_start_hour?: number | null;
  dnd_end_hour?: number | null;
  muted: boolean;
  volume: number;
  cooldown_secs: number;
  skip_when_focused: boolean;
  on_done: boolean;
  on_waiting_approval: boolean;
  on_stalled: boolean;
  on_retrying: boolean;
}

export type LlmProvider = "none" | "ollama" | "open_ai_compatible";

export interface LlmAssistSettings {
  enabled: boolean;
  provider: LlmProvider;
  endpoint: string;
  model: string;
  api_key_configured: boolean;
  api_key?: string | null;
  consent_granted: boolean;
  timeout_ms: number;
  cooldown_secs: number;
}

export interface PrivacySettings {
  redact_secrets: boolean;
  backfill_days: number;
  backfill_max_sessions: number;
  db_soft_limit_mb: number;
  retention_days?: number | null;
}

export interface HudSettings {
  always_visible: boolean;
  auto_hide_delay_secs: number;
  edge_peek_enabled: boolean;
  global_shortcut: string;
  active_skin_id: string;
  reduced_motion: boolean;
  scale: number;
  follow_fullscreen_spaces: boolean;
  anchor_x?: number | null;
  anchor_y?: number | null;
}

export interface AppSettings {
  schema_version: number;
  http_port: number;
  hud: HudSettings;
  notifications: NotificationSettings;
  llm_assist: LlmAssistSettings;
  privacy: PrivacySettings;
  demo_mode: boolean;
  demo_scenario: DemoScenario;
}

export interface SettingsPatch {
  http_port?: number | null;
  hud?: Partial<HudSettings>;
  notifications?: Partial<NotificationSettings>;
  llm_assist?: Partial<LlmAssistSettings>;
  privacy?: Partial<PrivacySettings>;
  demo_mode?: boolean;
  demo_scenario?: DemoScenario;
}

export interface HookInstallResult {
  target: HookTarget;
  installed: boolean;
  config_path: string;
  backup_path?: string | null;
  message: string;
}

export interface FocusResult {
  focused: boolean;
  strategy: string;
  needs_permission: boolean;
  permission_hint?: string | null;
  message: string;
}

export interface ArchiveOpResult {
  ok: boolean;
  path: string;
  bytes: number;
  message: string;
}

// ============================================================================
// IPC Event Name Constants (DESIGN.md Section 9.2)
// ============================================================================

export const TAURI_EVENTS = {
  HUD_STATE_UPDATED: "hud:state_updated",
  HUD_ALERT: "hud:alert",
  HUD_PREFERENCES: "hud:preferences",
  BACKFILL_PROGRESS: "backfill:progress",
  SKIN_CHANGED: "skin:changed",
} as const;

export type TauriEventName = (typeof TAURI_EVENTS)[keyof typeof TAURI_EVENTS];

export interface TauriEventPayloads {
  [TAURI_EVENTS.HUD_STATE_UPDATED]: HudSnapshot;
  [TAURI_EVENTS.HUD_ALERT]: HudAlert;
  [TAURI_EVENTS.HUD_PREFERENCES]: Pick<AppSettings, "hud" | "notifications">;
  [TAURI_EVENTS.BACKFILL_PROGRESS]: BackfillProgress;
  [TAURI_EVENTS.SKIN_CHANGED]: SkinChangedEvent;
}

// ============================================================================
// Pure Display / Normalization Helpers
// ============================================================================

export function agentKindKey(agent: AgentKind): string {
  if (typeof agent === "string") return agent;
  return agent.custom;
}

export function formatAgentLabel(agent: AgentKind): string {
  const key = agentKindKey(agent);
  switch (key) {
    case "claude_code":
      return "Claude Code";
    case "codex":
      return "Codex";
    case "antigravity":
      return "Antigravity";
    case "gemini_cli":
      return "Gemini CLI";
    case "open_code":
      return "OpenCode";
    default:
      return key;
  }
}

export function formatHostLabel(host: HostApp): string {
  switch (host) {
    case "terminal":
      return "Terminal";
    case "orca":
      return "Orca";
    case "codex_desktop":
      return "Codex App";
    case "antigravity_app":
      return "Antigravity";
    case "antigravity_ide":
      return "Antigravity IDE";
    case "unknown":
      return "Local";
  }
}
