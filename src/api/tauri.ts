/**
 * DeepDeep Tauri IPC Client & Browser Standalone Demo Engine
 *
 * Wraps all 14 Tauri v2 command groups and 4 event channels defined in
 * DESIGN.md Sections 9.1–9.2, aligned 1:1 with `deepdeep-core` Rust contracts.
 * Whenever `window.__TAURI_INTERNALS__` is absent (e.g. `pnpm dev` in a
 * standard browser or Vitest), transparently falls back to an interactive
 * standalone demo engine supporting all 5 scenarios from DESIGN.md Section 9.3
 * plus stateful mock implementations of every command.
 */

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import defaultWhaleManifestJson from "../../skins/default-whale/skin.json";
import { configureChime } from "../audio/chime";
import {
  TAURI_EVENTS,
  agentKindKey,
  type AgentKind,
  type AnalyticsFilter,
  type AnalyticsReport,
  type AnomalyKind,
  type AppSettings,
  type ArchiveOpResult,
  type BackfillProgress,
  type BucketLevel,
  type ConfidenceLevel,
  type DemoScenario,
  type EventRecord,
  type FocusResult,
  type HistoryQuery,
  type HookInstallResult,
  type HookTarget,
  type HostApp,
  type HudAlert,
  type HudMode,
  type HudSnapshot,
  type MascotState,
  type PagedSessions,
  type PlanItem,
  type PredictionSnapshotRecord,
  type RetrainSummary,
  type SessionProgressView,
  type SessionStatus,
  type SessionSummary,
  type SessionTrace,
  type SettingsPatch,
  type SkinChangedEvent,
  type SkinManifest,
  type StageKind,
  type StageSpanRecord,
  type TauriEventName,
  type TauriEventPayloads,
  type TurnRecord,
} from "../types/ipc";

export type { UnlistenFn };

// ============================================================================
// Runtime Detection
// ============================================================================

export function isTauriRuntime(): boolean {
  if (typeof window === "undefined") return false;
  const win = window as unknown as Record<string, unknown>;
  return Boolean(win.__TAURI_INTERNALS__);
}

// ============================================================================
// Default Skin & Settings Seeds (1:1 with config.rs & skin.rs)
// ============================================================================

export const DEFAULT_WHALE_SKIN: SkinManifest =
  defaultWhaleManifestJson as unknown as SkinManifest;

const CORAL_AURORA_DEMO_SKIN: SkinManifest = {
  ...DEFAULT_WHALE_SKIN,
  id: "coral-aurora-whale",
  name: "珊瑚极光鲸鱼娘（演示皮肤）",
  author: "DeepDeep Community",
  version: "1.0.0",
  dialogues: {
    ...DEFAULT_WHALE_SKIN.dialogues,
    idle_sleep: ["珊瑚礁里轻轻打个盹…zzZ"],
    coding: ["极光充能完毕，高速敲码中！"],
    celebrating: ["极光绽放！任务完美收官~"],
  },
};

function createDefaultSettings(): AppSettings {
  return {
    schema_version: 1,
    http_port: 47821,
    hud: {
      always_visible: false,
      auto_hide_delay_secs: 15,
      edge_peek_enabled: true,
      global_shortcut: "CommandOrControl+Shift+D",
      active_skin_id: DEFAULT_WHALE_SKIN.id,
      reduced_motion: false,
      scale: 1.0,
      follow_fullscreen_spaces: false,
      anchor_x: null,
      anchor_y: null,
    },
    notifications: {
      enabled: true,
      dnd_enabled: false,
      dnd_start_hour: null,
      dnd_end_hour: null,
      muted: false,
      volume: 0.6,
      cooldown_secs: 60,
      skip_when_focused: true,
      on_done: true,
      on_waiting_approval: true,
      on_stalled: true,
      on_retrying: true,
    },
    llm_assist: {
      enabled: false,
      provider: "none",
      endpoint: "http://127.0.0.1:11434",
      model: "qwen2.5:3b",
      api_key_configured: false,
      api_key: null,
      consent_granted: false,
      timeout_ms: 4000,
      cooldown_secs: 60,
    },
    privacy: {
      redact_secrets: true,
      backfill_days: 90,
      backfill_max_sessions: 500,
      db_soft_limit_mb: 500,
      retention_days: null,
    },
    demo_mode: true,
    demo_scenario: "orca_parallel",
  };
}

// ============================================================================
// Browser Standalone Demo Engine
// ============================================================================

type EventListenerMap = {
  [K in TauriEventName]: Set<(payload: TauriEventPayloads[K]) => void>;
};

interface MockHistoryEntry {
  summary: SessionSummary;
  turns: TurnRecord[];
  stage_spans: StageSpanRecord[];
  events: EventRecord[];
  predictions: PredictionSnapshotRecord[];
}

function asymptoticProgress(
  elapsedMs: number,
  remainingP50Ms: number,
  maxCap: number,
): number {
  const denom = Math.max(1, elapsedMs + Math.max(0, remainingP50Ms));
  const raw = (elapsedMs / denom) * 100;
  return Number(Math.max(2, Math.min(maxCap, raw)).toFixed(1));
}

function computePriorityScore(
  status: SessionStatus,
  anomaly: AnomalyKind | null | undefined,
  etaP50Ms: number,
  confidence: ConfidenceLevel,
): number {
  if (anomaly === "waiting_approval" || status === "waiting") return 100;
  if (anomaly === "stalled" || status === "stalled") return 85;
  if (anomaly === "retrying") return 75;
  if (status === "done") return 30;
  if (status === "running" && etaP50Ms < 20_000 && confidence !== "low") {
    return 65;
  }
  if (status === "running") return 50;
  return 0;
}

function stageToMascot(
  stage: StageKind,
  status: SessionStatus,
  anomaly?: AnomalyKind | null,
): MascotState {
  if (anomaly === "waiting_approval" || status === "waiting") {
    return "waiting_approval";
  }
  if (anomaly === "retrying" || anomaly === "stalled" || status === "stalled") {
    return "retrying_stalled";
  }
  if (status === "done" || stage === "done") {
    return "celebrating";
  }
  switch (stage) {
    case "exploring":
      return "exploring";
    case "planning":
      return "planning";
    case "coding":
    case "explicit_step":
    case "summarizing":
      return "coding";
    case "verifying":
      return "verifying";
    case "idle":
    default:
      return "idle_sleep";
  }
}

const DEMO_ARCHIVE_BYTES = 18_420_000;
const APPROVAL_CYCLE_MS = 36_000;

class BrowserDemoEngine {
  private settings: AppSettings = createDefaultSettings();
  private hudMode: HudMode = "compact";
  private pinnedSessionId: string | null = null;
  private dismissedSessionIds = new Set<string>();
  private approvedCycle: number | null = null;
  private skins: SkinManifest[] = [DEFAULT_WHALE_SKIN, CORAL_AURORA_DEMO_SKIN];
  private hooksInstalled: Record<HookTarget, boolean> = {
    claude_code: true,
    antigravity: false,
    codex: false,
  };

  private scenarioElapsedMs = 0;
  private lastTickWallMs = Date.now();
  private tickTimer: ReturnType<typeof setInterval> | null = null;
  private lastAlertKey: string | null = null;
  private alertSeq = 1;
  private history: MockHistoryEntry[] | undefined;

  private listeners: EventListenerMap = {
    [TAURI_EVENTS.HUD_STATE_UPDATED]: new Set(),
    [TAURI_EVENTS.HUD_ALERT]: new Set(),
    [TAURI_EVENTS.HUD_PREFERENCES]: new Set(),
    [TAURI_EVENTS.BACKFILL_PROGRESS]: new Set(),
    [TAURI_EVENTS.SKIN_CHANGED]: new Set(),
  };

  private get historyEntries() {
    return this.history ??= buildMockHistoryEntries();
  }

  public reset(): void {
    document.removeEventListener("visibilitychange", this.onVisibility);
    this.stopTimer();
    this.settings = createDefaultSettings();
    this.hudMode = "compact";
    this.pinnedSessionId = null;
    this.dismissedSessionIds.clear();
    this.approvedCycle = null;
    this.skins = [DEFAULT_WHALE_SKIN, CORAL_AURORA_DEMO_SKIN];
    this.hooksInstalled = {
      claude_code: true,
      antigravity: false,
      codex: false,
    };
    this.scenarioElapsedMs = 0;
    this.lastTickWallMs = Date.now();
    this.lastAlertKey = null;
    this.alertSeq = 1;
    this.history = undefined;
    for (const set of Object.values(this.listeners)) {
      set.clear();
    }
  }

  public subscribe<K extends TauriEventName>(
    event: K,
    handler: (payload: TauriEventPayloads[K]) => void,
  ): UnlistenFn {
    const bucket = this.listeners[event] as Set<
      (payload: TauriEventPayloads[K]) => void
    >;
    bucket.add(handler);
    if (this.liveListenerCount() > 0) {
      document.addEventListener("visibilitychange", this.onVisibility);
      this.ensureTimer();
    }

    return () => {
      bucket.delete(handler);
      if (this.liveListenerCount() === 0) {
        document.removeEventListener("visibilitychange", this.onVisibility);
        this.stopTimer();
      }
    };
  }

  private liveListenerCount(): number {
    return (
      this.listeners[TAURI_EVENTS.HUD_STATE_UPDATED].size +
      this.listeners[TAURI_EVENTS.HUD_ALERT].size
    );
  }

  private emit<K extends TauriEventName>(
    event: K,
    payload: TauriEventPayloads[K],
  ): void {
    const bucket = this.listeners[event] as Set<
      (payload: TauriEventPayloads[K]) => void
    >;
    for (const fn of bucket) {
      try {
        fn(payload);
      } catch (error) {
        console.error("DeepDeep event listener failed", event, error);
      }
    }
  }

  private onVisibility = () => {
    if (document.hidden) this.stopTimer();
    else this.ensureTimer();
  };

  private ensureTimer(): void {
    if (this.tickTimer !== null || !this.settings.demo_mode || document.hidden) return;
    if (!this.liveListenerCount()) return;
    this.lastTickWallMs = Date.now();
    this.tickTimer = setInterval(() => {
      const now = Date.now();
      const delta = Math.max(50, Math.min(2000, now - this.lastTickWallMs));
      this.lastTickWallMs = now;
      this.tick(delta);
    }, 1000);
  }

  private stopTimer(): void {
    if (this.tickTimer !== null) {
      clearInterval(this.tickTimer);
      this.tickTimer = null;
    }
  }

  public tick(deltaMs = 1000): HudSnapshot {
    if (this.settings.demo_mode) {
      this.scenarioElapsedMs += Math.max(0, deltaMs);
    }
    const snapshot = this.buildSnapshot(true);
    this.emit(TAURI_EVENTS.HUD_STATE_UPDATED, snapshot);
    return snapshot;
  }

  public getSnapshot(): HudSnapshot {
    return this.buildSnapshot(false);
  }

  public pinSession(sessionId: string | null): void {
    this.pinnedSessionId = sessionId;
    this.emit(TAURI_EVENTS.HUD_STATE_UPDATED, this.buildSnapshot(false));
  }

  public dismissSession(sessionId: string): void {
    this.dismissedSessionIds.add(sessionId);
    if (this.pinnedSessionId === sessionId) {
      this.pinnedSessionId = null;
    }
    this.emit(TAURI_EVENTS.HUD_STATE_UPDATED, this.buildSnapshot(false));
  }

  public focusSessionWindow(sessionId: string): FocusResult {
    const snapshot = this.buildSnapshot(false);
    const target = snapshot.sessions.find((s) => s.session_id === sessionId);

    // Clicking to focus an approval-waiting session in demo mode resolves approval interactively
    if (target && target.anomaly === "waiting_approval") {
      this.approvedCycle = Math.floor(this.scenarioElapsedMs / APPROVAL_CYCLE_MS);
      this.emit(TAURI_EVENTS.HUD_STATE_UPDATED, this.buildSnapshot(false));
    }

    if (!target) {
      return {
        focused: false,
        strategy: "demo_mock",
        needs_permission: false,
        permission_hint: null,
        message: `未找到活跃会话 ${sessionId}`,
      };
    }

    return {
      focused: true,
      strategy: "demo_mock",
      needs_permission: false,
      permission_hint: null,
      message: `已模拟唤起 ${target.host_app} 窗口（${target.repo_name ?? "workspace"} · ${target.branch ?? "main"}）`,
    };
  }

  public setHudMode(mode: HudMode): void {
    this.hudMode = mode;
    this.emit(TAURI_EVENTS.HUD_STATE_UPDATED, this.buildSnapshot(false));
  }

  public setDemoMode(enabled: boolean, scenario?: DemoScenario): void {
    this.settings.demo_mode = enabled;
    if (scenario) {
      this.settings.demo_scenario = scenario;
    }
    this.scenarioElapsedMs = 0;
    this.lastTickWallMs = Date.now();
    this.dismissedSessionIds.clear();
    this.approvedCycle = null;
    this.lastAlertKey = null;
    this.pinnedSessionId = null;

    if (enabled) {
      this.ensureTimer();
    } else {
      this.stopTimer();
    }

    this.emit(TAURI_EVENTS.HUD_STATE_UPDATED, this.buildSnapshot(false));
  }

  public getSettings(): AppSettings {
    return structuredClone(this.settings);
  }

  public updateSettings(patch: SettingsPatch): AppSettings {
    if (patch.http_port !== undefined && patch.http_port !== null) {
      this.settings.http_port = patch.http_port;
    }
    if (patch.hud) {
      this.settings.hud = { ...this.settings.hud, ...patch.hud };
    }
    if (patch.notifications) {
      this.settings.notifications = {
        ...this.settings.notifications,
        ...patch.notifications,
      };
      configureChime({
        muted: this.settings.notifications.muted,
        volume: this.settings.notifications.volume,
      });
    }
    if (patch.llm_assist) {
      this.settings.llm_assist = {
        ...this.settings.llm_assist,
        ...patch.llm_assist,
      };
    }
    if (patch.privacy) {
      this.settings.privacy = { ...this.settings.privacy, ...patch.privacy };
    }
    if (patch.hud || patch.notifications) {
      const { hud, notifications } = this.settings;
      this.emit(TAURI_EVENTS.HUD_PREFERENCES, { hud, notifications });
    }
    if (patch.demo_mode !== undefined || patch.demo_scenario !== undefined) {
      this.setDemoMode(patch.demo_mode ?? this.settings.demo_mode, patch.demo_scenario);
      return this.getSettings();
    }

    this.emit(TAURI_EVENTS.HUD_STATE_UPDATED, this.buildSnapshot(false));
    return this.getSettings();
  }

  public listSkins(): SkinManifest[] {
    return this.skins.map((s) => structuredClone(s));
  }

  public importSkinPack(path: string): SkinManifest {
    const rawName = path.split(/[/\\]/).pop() ?? "custom-skin.ddskin";
    const slug = rawName
      .replace(/\.ddskin$/i, "")
      .replace(/[^a-zA-Z0-9_-]/g, "-")
      .toLowerCase();
    const id = slug || `custom-${this.skins.length + 1}`;
    const existing = this.skins.find((s) => s.id === id);
    if (existing) {
      return structuredClone(existing);
    }
    const manifest: SkinManifest = {
      ...DEFAULT_WHALE_SKIN,
      id,
      name: `自定义皮肤 (${id})`,
      author: "Local Import",
      version: "1.0.0",
    };
    this.skins.push(manifest);
    return structuredClone(manifest);
  }

  public setActiveSkin(skinId: string): SkinManifest {
    const found =
      this.skins.find((s) => s.id === skinId) ?? DEFAULT_WHALE_SKIN;
    this.settings.hud.active_skin_id = found.id;
    const payload: SkinChangedEvent = {
      skin_id: found.id,
      manifest: structuredClone(found),
    };
    this.emit(TAURI_EVENTS.SKIN_CHANGED, payload);
    this.emit(TAURI_EVENTS.HUD_STATE_UPDATED, this.buildSnapshot(false));
    return structuredClone(found);
  }

  public installHooks(target: HookTarget): HookInstallResult {
    this.hooksInstalled[target] = true;
    const pathMap: Record<HookTarget, string> = {
      claude_code: "~/.claude/settings.json",
      antigravity: "~/.gemini/antigravity/hooks.json",
      codex: "~/.codex/config.toml",
    };
    const configPath = pathMap[target];
    return {
      target,
      installed: true,
      config_path: configPath,
      backup_path: `${configPath}.deepdeep.bak`,
      message: `已为 ${target} 安全备份并合并注册 DeepDeep Hooks（演示模式）`,
    };
  }

  public uninstallHooks(target: HookTarget): HookInstallResult {
    this.hooksInstalled[target] = false;
    const pathMap: Record<HookTarget, string> = {
      claude_code: "~/.claude/settings.json",
      antigravity: "~/.gemini/antigravity/hooks.json",
      codex: "~/.codex/config.toml",
    };
    return {
      target,
      installed: false,
      config_path: pathMap[target],
      backup_path: null,
      message: `已精确移除 ${target} 中的 DeepDeep Hook 条目，保留原有配置`,
    };
  }

  public getAnalytics(filter: AnalyticsFilter = {}): AnalyticsReport {
    const now = Date.now();
    const cutoff =
      filter.days && filter.days > 0 ? now - filter.days * 86_400_000 : 0;

    const filtered = this.historyEntries.filter((entry) => {
      const s = entry.summary;
      if (filter.repo_id && s.repo_id !== filter.repo_id) return false;
      if (
        filter.agent &&
        agentKindKey(s.agent) !== agentKindKey(filter.agent)
      ) {
        return false;
      }
      if (filter.model && s.model !== filter.model) return false;
      if (cutoff > 0 && s.started_at_ms < cutoff) return false;
      return true;
    });

    const totalSessions = filtered.length;
    const totalTurns = filtered.reduce((acc, e) => acc + e.turns.length, 0);
    const totalDuration = filtered.reduce(
      (acc, e) => acc + e.summary.duration_ms,
      0,
    );
    const avgTurnDurationMs =
      totalTurns > 0 ? Math.round(totalDuration / totalTurns) : 0;

    const phases: StageKind[] = [
      "exploring",
      "planning",
      "coding",
      "verifying",
      "summarizing",
    ];
    const phaseDurations = new Map<StageKind, number[]>();
    for (const p of phases) phaseDurations.set(p, []);

    for (const entry of filtered) {
      for (const span of entry.stage_spans) {
        const key = phases.includes(span.stage_kind)
          ? span.stage_kind
          : "coding";
        phaseDurations.get(key)?.push(span.duration_ms ?? 25_000);
      }
    }

    const phaseTotals = phases.map((p) => {
      const vals = (phaseDurations.get(p) ?? []).slice().sort((a, b) => a - b);
      const sum = vals.reduce((a, b) => a + b, 0);
      return { stage_kind: p, vals, sum };
    });
    const grandStageSum = Math.max(
      1,
      phaseTotals.reduce((a, b) => a + b.sum, 0),
    );

    const stageBreakdown = phaseTotals.map(({ stage_kind, vals, sum }) => {
      const count = vals.length;
      const avg = count > 0 ? Math.round(sum / count) : 0;
      const p50 = count > 0 ? vals[Math.floor(count * 0.5)] : 0;
      const p80 =
        count > 0 ? vals[Math.min(count - 1, Math.floor(count * 0.8))] : 0;
      return {
        stage_kind,
        avg_duration_ms: avg,
        p50_duration_ms: p50,
        p80_duration_ms: p80,
        share_pct: Number(((sum / grandStageSum) * 100).toFixed(1)),
        sample_count: count,
      };
    });

    const slowestCommands = [
      {
        repo_id: "github.com/bernardleex526/deepdeep",
        command_sig: "cargo test",
        sample_count: 64,
        success_rate: 0.84,
        fail_rate: 0.16,
        p50_ms: 38_000,
        p80_ms: 62_000,
      },
      {
        repo_id: "github.com/acme/payments-api",
        command_sig: "pytest",
        sample_count: 49,
        success_rate: 0.76,
        fail_rate: 0.24,
        p50_ms: 52_000,
        p80_ms: 89_000,
      },
      {
        repo_id: "github.com/bernardleex526/deepdeep",
        command_sig: "pnpm build",
        sample_count: 58,
        success_rate: 0.93,
        fail_rate: 0.07,
        p50_ms: 14_500,
        p80_ms: 22_000,
      },
      {
        repo_id: "github.com/acme/web-studio",
        command_sig: "npm run lint",
        sample_count: 41,
        success_rate: 0.88,
        fail_rate: 0.12,
        p50_ms: 11_200,
        p80_ms: 18_400,
      },
      {
        repo_id: "github.com/bernardleex526/deepdeep",
        command_sig: "cargo clippy",
        sample_count: 35,
        success_rate: 0.91,
        fail_rate: 0.09,
        p50_ms: 26_000,
        p80_ms: 41_000,
      },
    ].filter((cmd) => !filter.repo_id || cmd.repo_id === filter.repo_id);

    const trendDays = Math.min(filter.days ?? 14, 14);
    const accuracyTrend = Array.from({ length: trendDays }, (_, i) => {
      const dayTs = now - (trendDays - 1 - i) * 86_400_000;
      const date = new Date(dayTs).toISOString().slice(0, 10);
      const mae = Math.max(
        11_500,
        Math.round(28_000 - i * 1_150 + ((i % 3) - 1) * 900),
      );
      const p80 = Number(
        Math.min(
          0.86,
          Math.max(0.71, 0.72 + i * 0.008 + (i % 2 === 0 ? 0.01 : -0.005)),
        ).toFixed(3),
      );
      return {
        date,
        mae_ms: mae,
        p80_coverage: p80,
        snapshot_count: 14 + (i % 5) * 4,
      };
    });

    const overallMae =
      accuracyTrend.length > 0
        ? Math.round(
            accuracyTrend.reduce((a, p) => a + p.mae_ms, 0) /
              accuracyTrend.length,
          )
        : 0;
    const overallP80 =
      accuracyTrend.length > 0
        ? Number(
            (
              accuracyTrend.reduce((a, p) => a + p.p80_coverage, 0) /
              accuracyTrend.length
            ).toFixed(3),
          )
        : 0;

    const availableRepos = Array.from(
      new Set(
        this.historyEntries
          .map((e) => e.summary.repo_id)
          .filter((r): r is string => Boolean(r)),
      ),
    );
    const availableAgentsMap = new Map<string, AgentKind>();
    for (const e of this.historyEntries) {
      availableAgentsMap.set(agentKindKey(e.summary.agent), e.summary.agent);
    }
    const availableAgents = Array.from(availableAgentsMap.values());
    const availableModels = Array.from(
      new Set(
        this.historyEntries
          .map((e) => e.summary.model)
          .filter((m): m is string => Boolean(m)),
      ),
    );

    return {
      total_sessions: totalSessions,
      total_turns: totalTurns,
      overall_mae_ms: overallMae,
      overall_p80_coverage: overallP80,
      avg_turn_duration_ms: avgTurnDurationMs,
      stage_breakdown: stageBreakdown,
      slowest_commands: slowestCommands,
      accuracy_trend: accuracyTrend,
      available_repos: availableRepos,
      available_agents: availableAgents,
      available_models: availableModels,
      db_size_bytes: DEMO_ARCHIVE_BYTES,
    };
  }

  public listHistorySessions(query: HistoryQuery): PagedSessions {
    const now = Date.now();
    const cutoff =
      query.days && query.days > 0 ? now - query.days * 86_400_000 : 0;
    const needle = query.search?.trim().toLowerCase() ?? "";

    const matched = this.historyEntries
      .map((e) => e.summary)
      .filter((s) => {
        if (query.repo_id && s.repo_id !== query.repo_id) return false;
        if (
          query.agent &&
          agentKindKey(s.agent) !== agentKindKey(query.agent)
        ) {
          return false;
        }
        if (query.model && s.model !== query.model) return false;
        if (query.status && s.status !== query.status) return false;
        if (cutoff > 0 && s.started_at_ms < cutoff) return false;
        if (needle) {
          const hay = `${s.title} ${s.branch ?? ""} ${s.repo_id ?? ""} ${s.model ?? ""}`.toLowerCase();
          if (!hay.includes(needle)) return false;
        }
        return true;
      })
      .sort((a, b) => b.started_at_ms - a.started_at_ms);

    const page = Math.max(1, query.page ?? 1);
    const pageSize = Math.max(1, Math.min(100, query.page_size ?? 20));
    const start = (page - 1) * pageSize;

    return {
      items: matched.slice(start, start + pageSize),
      total: matched.length,
      page,
      page_size: pageSize,
    };
  }

  public getSessionTrace(sessionId: string): SessionTrace {
    const found = this.historyEntries.find((e) => e.summary.session_id === sessionId);
    if (!found) throw new Error("未找到该会话的历史记录");
    return structuredClone({
      session: found.summary,
      turns: found.turns,
      stage_spans: found.stage_spans,
      events: found.events,
      predictions: found.predictions,
    });
  }

  public retrainBaseline(): RetrainSummary {
    return {
      buckets_updated: 28,
      commands_updated: 14,
      sessions_processed: this.historyEntries.length,
      duration_ms: 84,
    };
  }

  public exportArchive(path: string): ArchiveOpResult {
    return {
      ok: true,
      path: path || "deepdeep-archive-backup.sqlite",
      bytes: DEMO_ARCHIVE_BYTES,
      message: "已导出本地归档数据库快照（演示模式）",
    };
  }

  public importArchive(path: string): ArchiveOpResult {
    return {
      ok: true,
      path: path || "deepdeep-archive-backup.sqlite",
      bytes: DEMO_ARCHIVE_BYTES,
      message: "已导入历史归档并重建 ETA 基线（演示模式）",
    };
  }

  private maybeEmitAlert(
    key: string,
    sessionId: string,
    kind: HudAlert["kind"],
    title: string,
    message: string,
  ): void {
    if (this.lastAlertKey === key || this.dismissedSessionIds.has(sessionId)) return;
    this.lastAlertKey = key;

    const alert: HudAlert = {
      alert_id: `demo_alert_${this.alertSeq++}`,
      session_id: sessionId,
      kind,
      title,
      message,
      sound: this.settings.notifications.muted ? null : kind,
      timestamp_ms: Date.now(),
    };
    this.emit(TAURI_EVENTS.HUD_ALERT, alert);
  }

  private buildSnapshot(emitAlerts: boolean): HudSnapshot {
    const now = Date.now();
    if (!this.settings.demo_mode) {
      return {
        timestamp_ms: now,
        focus_session_id: null,
        pinned_session_id: null,
        mascot_state: "idle_sleep",
        sessions: [],
        active_count: 0,
        demo_mode: false,
        demo_scenario: null,
        dnd_enabled: this.settings.notifications.dnd_enabled,
        muted: this.settings.notifications.muted,
        active_skin_id: this.settings.hud.active_skin_id,
        hud_mode: this.hudMode,
      };
    }

    const rawSessions = this.generateScenarioSessions(
      this.settings.demo_scenario,
      this.scenarioElapsedMs,
      now,
      emitAlerts,
    );

    const visibleSessions = rawSessions
      .filter((s) => !this.dismissedSessionIds.has(s.session_id))
      .map((s) => ({
        ...s,
        is_pinned: s.session_id === this.pinnedSessionId,
      }))
      .sort((a, b) => {
        if (a.is_pinned !== b.is_pinned) return a.is_pinned ? -1 : 1;
        if (b.priority_score !== a.priority_score) {
          return b.priority_score - a.priority_score;
        }
        return b.last_event_at_ms - a.last_event_at_ms;
      });

    const focusSession = visibleSessions[0];

    return {
      timestamp_ms: now,
      focus_session_id: focusSession ? focusSession.session_id : null,
      pinned_session_id: focusSession?.is_pinned ? focusSession.session_id : null,
      mascot_state: focusSession ? focusSession.mascot_state : "idle_sleep",
      sessions: visibleSessions,
      active_count: visibleSessions.filter((s) => s.status !== "done").length,
      demo_mode: true,
      demo_scenario: this.settings.demo_scenario,
      dnd_enabled: this.settings.notifications.dnd_enabled,
      muted: this.settings.notifications.muted,
      active_skin_id: this.settings.hud.active_skin_id,
      hud_mode: this.hudMode,
    };
  }

  private generateScenarioSessions(
    scenario: DemoScenario,
    elapsedMs: number,
    now: number,
    emitAlerts: boolean,
  ): SessionProgressView[] {
    switch (scenario) {
      case "single_smooth":
        return this.buildSingleSmoothScenario(elapsedMs, now, emitAlerts);
      case "orca_parallel":
        return this.buildOrcaParallelScenario(elapsedMs, now, emitAlerts);
      case "approval_preempt":
        return this.buildApprovalPreemptScenario(elapsedMs, now, emitAlerts);
      case "retry_overrun":
        return this.buildRetryOverrunScenario(elapsedMs, now, emitAlerts);
      case "stalled_recovery":
        return this.buildStalledRecoveryScenario(elapsedMs, now, emitAlerts);
    }
  }

  // Scenario 1: Single smooth explicit 5-step plan -> Celebrating loop
  private buildSingleSmoothScenario(
    elapsedMs: number,
    now: number,
    emitAlerts: boolean,
  ): SessionProgressView[] {
    const cycleMs = 46_000;
    const t = elapsedMs % cycleMs;
    const cycleIdx = Math.floor(elapsedMs / cycleMs);

    const steps: Array<{
      id: string;
      label: string;
      stage: StageKind;
      durationMs: number;
      tool: string;
      cmd: string | null;
      baselineP50: number;
      baselineP80: number;
    }> = [
      {
        id: "step_1",
        label: "定位核心预测器与状态机接口",
        stage: "exploring",
        durationMs: 6_000,
        tool: "Grep",
        cmd: null,
        baselineP50: 18_000,
        baselineP80: 30_000,
      },
      {
        id: "step_2",
        label: "制定条件生存分析与回退方案",
        stage: "planning",
        durationMs: 6_000,
        tool: "TodoWrite",
        cmd: null,
        baselineP50: 22_000,
        baselineP80: 35_000,
      },
      {
        id: "step_3",
        label: "编写 L1–L5 经验贝叶斯模块",
        stage: "coding",
        durationMs: 10_000,
        tool: "Edit",
        cmd: null,
        baselineP50: 45_000,
        baselineP80: 72_000,
      },
      {
        id: "step_4",
        label: "运行 cargo test 验证回归测试",
        stage: "verifying",
        durationMs: 9_000,
        tool: "Bash",
        cmd: "cargo test",
        baselineP50: 38_000,
        baselineP80: 62_000,
      },
      {
        id: "step_5",
        label: "汇总改动与验证结果",
        stage: "summarizing",
        durationMs: 5_000,
        tool: "AssistantText",
        cmd: null,
        baselineP50: 14_000,
        baselineP80: 24_000,
      },
    ];

    const workTotalMs = steps.reduce((a, s) => a + s.durationMs, 0); // 36s
    const isDone = t >= workTotalMs;

    let acc = 0;
    let activeIdx = steps.length - 1;
    let stageElapsedDemo = 0;
    for (let i = 0; i < steps.length; i++) {
      if (t < acc + steps[i].durationMs) {
        activeIdx = i;
        stageElapsedDemo = t - acc;
        break;
      }
      acc += steps[i].durationMs;
    }

    const timeScale = 3.5;
    const planItems: PlanItem[] = steps.map((s, idx) => {
      if (isDone || idx < activeIdx) {
        return {
          id: s.id,
          label: s.label,
          status: "completed",
          elapsed_ms: Math.round(s.durationMs * timeScale),
          estimated_ms: s.baselineP50,
          is_added_dynamically: false,
        };
      }
      if (idx === activeIdx) {
        return {
          id: s.id,
          label: s.label,
          status: "in_progress",
          elapsed_ms: Math.round(stageElapsedDemo * timeScale),
          estimated_ms: s.baselineP50,
          is_added_dynamically: false,
        };
      }
      return {
        id: s.id,
        label: s.label,
        status: "pending",
        elapsed_ms: null,
        estimated_ms: s.baselineP50,
        is_added_dynamically: false,
      };
    });

    if (isDone && emitAlerts) {
      this.maybeEmitAlert(
        `single_done_${cycleIdx}`,
        "sess_demo_single",
        "done",
        "DeepDeep 任务已完成",
        "5/5 步计划全部通过，cargo test 全绿收工！",
      );
    }

    const activeStep = steps[activeIdx];
    const stageKind: StageKind = isDone ? "done" : activeStep.stage;
    const stageElapsedReal = isDone
      ? Math.round(activeStep.durationMs * timeScale)
      : Math.round(stageElapsedDemo * timeScale);
    const stageRemP50 = isDone
      ? 0
      : Math.max(
          1_500,
          Math.round((activeStep.durationMs - stageElapsedDemo) * timeScale),
        );
    const turnElapsedReal = Math.round(Math.min(t, workTotalMs) * timeScale);
    const turnRemP50 = isDone
      ? 0
      : Math.max(1_500, Math.round((workTotalMs - t) * timeScale));
    const status: SessionStatus = isDone ? "done" : "running";
    const confidence: ConfidenceLevel = "high";

    const remainingAfterCurrent = Math.max(0, steps.length - 1 - activeIdx);
    const reasonText = isDone
      ? "全部 5 步计划已完成，比本仓库历史均值快 14%"
      : activeStep.cmd
        ? `正在运行 ${activeStep.cmd}（本仓库历史 P50 38s），之后还剩 ${remainingAfterCurrent} 步计划`
        : activeIdx >= 2
          ? `前 ${activeIdx} 步比平时快 18%，剩余 ${remainingAfterCurrent + 1} 步按新节奏预估`
          : `命中本仓库 L1 基线（24 个历史样本），正在执行第 ${activeIdx + 1}/5 步`;

    return [
      {
        session_id: "sess_demo_single",
        agent: "claude_code",
        host_app: "terminal",
        model: "claude-sonnet-4",
        repo_id: "github.com/bernardleex526/deepdeep",
        repo_name: "deepdeep",
        cwd: "/Users/dev/code/deepdeep",
        branch: "feat/eta-engine",
        title: "实现条件生存分析与 L1–L5 平滑回退预测器",
        status,
        archetype: "feature",
        anomaly: null,
        retry_round: 0,
        mascot_state: stageToMascot(stageKind, status, null),
        priority_score: computePriorityScore(
          status,
          null,
          turnRemP50,
          confidence,
        ),
        is_pinned: false,
        is_demo: true,
        active_tool: isDone ? null : activeStep.tool,
        active_command: isDone ? null : activeStep.cmd,
        stage_progress: {
          mode: "explicit_step",
          stage_kind: stageKind,
          label: isDone
            ? "5/5 全部步骤已完成"
            : `${activeIdx + 1}/${steps.length} ${activeStep.label}`,
          step_index: isDone ? steps.length : activeIdx + 1,
          total_steps: steps.length,
          elapsed_ms: stageElapsedReal,
          progress_pct: isDone
            ? 100
            : asymptoticProgress(stageElapsedReal, stageRemP50, 98),
          eta_p50_ms: stageRemP50,
          eta_p80_ms: Math.round(stageRemP50 * 1.32),
          eta_low_ms: Math.round(stageRemP50 * 0.78),
          eta_high_ms: Math.round(stageRemP50 * 1.38),
          baseline_p50_ms: activeStep.baselineP50,
          baseline_p80_ms: activeStep.baselineP80,
          is_overrun: false,
          overrun_ms: 0,
        },
        turn_progress: {
          completed_units: isDone ? steps.length : activeIdx,
          estimated_total_units: steps.length,
          elapsed_ms: turnElapsedReal,
          progress_pct: isDone
            ? 100
            : asymptoticProgress(turnElapsedReal, turnRemP50, 98),
          eta_p50_ms: turnRemP50,
          eta_p80_ms: Math.round(turnRemP50 * 1.3),
          eta_low_ms: Math.round(turnRemP50 * 0.8),
          eta_high_ms: Math.round(turnRemP50 * 1.35),
          pace_factor: 0.84,
        },
        plan_items: planItems,
        confidence,
        bucket_level: "L1",
        sample_count: 24,
        reason_text: reasonText,
        llm_diagnostic: null,
        similar_sessions: [
          {
            session_id: "hist_sess_01",
            title: "补全命令归一化与 P50/P80 滑动窗口",
            duration_ms: 142_000,
            ended_at_ms: now - 86_400_000,
            outcome: "completed",
          },
          {
            session_id: "hist_sess_02",
            title: "实现双层阶段状态机防抖滞后规则",
            duration_ms: 168_000,
            ended_at_ms: now - 2 * 86_400_000,
            outcome: "completed",
          },
        ],
        started_at_ms: now - turnElapsedReal,
        last_event_at_ms: now - 400,
        subagent_count: 0,
      },
    ];
  }

  // Scenario 2: 4 parallel Orca worktree sessions sharing the same repo
  private buildOrcaParallelScenario(
    elapsedMs: number,
    now: number,
    emitAlerts: boolean,
  ): SessionProgressView[] {
    const cycleMs = 40_000;
    const t = elapsedMs % cycleMs;
    const cycleIdx = Math.floor(elapsedMs / cycleMs);

    const aDone = t >= 28_000;
    const aRemP50 = aDone ? 0 : Math.max(2_000, Math.round((28_000 - t) * 1.3));
    const aElapsed = Math.round(Math.min(t, 28_000) * 1.3) + 18_000;
    const aStatus: SessionStatus = aDone ? "done" : "running";
    if (aDone && emitAlerts) {
      this.maybeEmitAlert(
        `orca_a_done_${cycleIdx}`,
        "sess_orca_eta",
        "done",
        "Orca · fix/eta-survival 已完成",
        "Codex 验证通过，cargo test 全绿！",
      );
    }

    const bElapsed = Math.round(t * 2.2) + 34_000;
    const bRemP50 = Math.max(18_000, 115_000 - Math.round(t * 2.1));

    const cElapsed = Math.round(t * 1.6) + 12_000;
    const cRemP50 = Math.max(24_000, 74_000 - Math.round(t * 1.4));

    const dElapsed = Math.round(t * 1.3) + 9_000;
    const dRemP50 = Math.max(32_000, 98_000 - Math.round(t * 1.1));

    return [
      {
        session_id: "sess_orca_eta",
        agent: "codex",
        host_app: "orca",
        model: "gpt-codex",
        repo_id: "github.com/bernardleex526/deepdeep",
        repo_name: "deepdeep",
        cwd: "/Users/dev/worktrees/deepdeep-fix-eta",
        branch: "fix/eta-survival",
        title: "修复长尾预测偏差并补充单元测试",
        status: aStatus,
        archetype: "bugfix",
        anomaly: null,
        retry_round: 0,
        mascot_state: stageToMascot(aDone ? "done" : "verifying", aStatus, null),
        priority_score: computePriorityScore(aStatus, null, aRemP50, "high"),
        is_pinned: false,
        is_demo: true,
        active_tool: aDone ? null : "shell",
        active_command: aDone ? null : "cargo test",
        stage_progress: {
          mode: "explicit_step",
          stage_kind: aDone ? "done" : "verifying",
          label: aDone ? "3/3 测试验证全部通过" : "3/3 运行 cargo test 验证",
          step_index: 3,
          total_steps: 3,
          elapsed_ms: aElapsed,
          progress_pct: aDone ? 100 : asymptoticProgress(aElapsed, aRemP50, 98),
          eta_p50_ms: aRemP50,
          eta_p80_ms: Math.round(aRemP50 * 1.28),
          eta_low_ms: Math.round(aRemP50 * 0.8),
          eta_high_ms: Math.round(aRemP50 * 1.32),
          baseline_p50_ms: 38_000,
          baseline_p80_ms: 62_000,
          is_overrun: false,
          overrun_ms: 0,
        },
        turn_progress: {
          completed_units: aDone ? 3 : 2,
          estimated_total_units: 3,
          elapsed_ms: aElapsed + 52_000,
          progress_pct: aDone
            ? 100
            : asymptoticProgress(aElapsed + 52_000, aRemP50, 98),
          eta_p50_ms: aRemP50,
          eta_p80_ms: Math.round(aRemP50 * 1.28),
          eta_low_ms: Math.round(aRemP50 * 0.8),
          eta_high_ms: Math.round(aRemP50 * 1.32),
          pace_factor: 0.91,
        },
        plan_items: [
          {
            id: "orca_a_1",
            label: "复现极小方差下 log-normal 溢出",
            status: "completed",
            elapsed_ms: 21_000,
            is_added_dynamically: false,
          },
          {
            id: "orca_a_2",
            label: "添加 sigma 下限与离散网格保护",
            status: "completed",
            elapsed_ms: 31_000,
            is_added_dynamically: false,
          },
          {
            id: "orca_a_3",
            label: "运行 cargo test 验证回归套件",
            status: aDone ? "completed" : "in_progress",
            elapsed_ms: aElapsed,
            estimated_ms: 38_000,
            is_added_dynamically: false,
          },
        ],
        confidence: "high",
        bucket_level: "L1",
        sample_count: 32,
        reason_text: aDone
          ? "3/3 步已完成，准备合并回主分支"
          : aRemP50 < 20_000
            ? "即将完成！正在收尾 cargo test（本仓库共享 worktree 基线 P50 38s）"
            : "正在运行 cargo test（本仓库共享 worktree 基线 P50 38s）",
        llm_diagnostic: null,
        similar_sessions: [
          {
            session_id: "hist_sess_01",
            title: "补全命令归一化与 P50/P80 滑动窗口",
            duration_ms: 142_000,
            ended_at_ms: now - 86_400_000,
            outcome: "completed",
          },
        ],
        started_at_ms: now - (aElapsed + 52_000),
        last_event_at_ms: now - 300,
        subagent_count: 0,
      },
      {
        session_id: "sess_orca_hud",
        agent: "claude_code",
        host_app: "orca",
        model: "claude-sonnet-4",
        repo_id: "github.com/bernardleex526/deepdeep",
        repo_name: "deepdeep",
        cwd: "/Users/dev/worktrees/deepdeep-feat-hud",
        branch: "feat/hud-capsule",
        title: "实现悬浮窗双进度条与鲸鱼娘动画",
        status: "running",
        archetype: "feature",
        anomaly: null,
        retry_round: 0,
        mascot_state: "coding",
        priority_score: 50,
        is_pinned: false,
        is_demo: true,
        active_tool: "Edit",
        active_command: null,
        stage_progress: {
          mode: "explicit_step",
          stage_kind: "coding",
          label: "步骤 2/4 · 编写悬浮窗与任务队列",
          step_index: 2,
          total_steps: 4,
          elapsed_ms: bElapsed,
          progress_pct: asymptoticProgress(
            bElapsed,
            Math.round(bRemP50 * 0.48),
            98,
          ),
          eta_p50_ms: Math.round(bRemP50 * 0.48),
          eta_p80_ms: Math.round(bRemP50 * 0.65),
          eta_low_ms: Math.round(bRemP50 * 0.36),
          eta_high_ms: Math.round(bRemP50 * 0.7),
          baseline_p50_ms: 68_000,
          baseline_p80_ms: 105_000,
          is_overrun: false,
          overrun_ms: 0,
        },
        turn_progress: {
          completed_units: 1,
          estimated_total_units: 4,
          elapsed_ms: bElapsed + 26_000,
          progress_pct: asymptoticProgress(bElapsed + 26_000, bRemP50, 98),
          eta_p50_ms: bRemP50,
          eta_p80_ms: Math.round(bRemP50 * 1.35),
          eta_low_ms: Math.round(bRemP50 * 0.78),
          eta_high_ms: Math.round(bRemP50 * 1.42),
          pace_factor: 0.94,
        },
        plan_items: [
          {
            id: "orca_b_1",
            label: "梳理 IPC 类型与状态色调映射",
            status: "completed",
            elapsed_ms: 26_000,
            is_added_dynamically: false,
          },
          {
            id: "orca_b_2",
            label: "编写 FocusCapsule 与展开队列",
            status: "in_progress",
            elapsed_ms: bElapsed,
            estimated_ms: 68_000,
            is_added_dynamically: false,
          },
          {
            id: "orca_b_3",
            label: "接入鲸鱼娘分层 SVG 动画层",
            status: "pending",
            estimated_ms: 54_000,
            is_added_dynamically: false,
          },
          {
            id: "orca_b_4",
            label: "运行 pnpm build 与组件单测",
            status: "pending",
            estimated_ms: 28_000,
            is_added_dynamically: false,
          },
        ],
        confidence: "medium",
        bucket_level: "L1",
        sample_count: 19,
        reason_text:
          "多 worktree 共享仓库基线 L1，正在编写前端胶囊组件，之后还剩 2 步",
        llm_diagnostic: null,
        similar_sessions: [],
        started_at_ms: now - (bElapsed + 26_000),
        last_event_at_ms: now - 150,
        subagent_count: 1,
      },
      {
        session_id: "sess_orca_skin",
        agent: "antigravity",
        host_app: "orca",
        model: "gemini-pro",
        repo_id: "github.com/bernardleex526/deepdeep",
        repo_name: "deepdeep",
        cwd: "/Users/dev/worktrees/deepdeep-skin-loader",
        branch: "feat/skin-loader",
        title: "检查皮肤包路径与热加载逻辑",
        status: "running",
        archetype: "feature",
        anomaly: null,
        retry_round: 0,
        mascot_state: "exploring",
        priority_score: 50,
        is_pinned: false,
        is_demo: true,
        active_tool: "view_file",
        active_command: null,
        stage_progress: {
          mode: "implicit_phase",
          stage_kind: "exploring",
          label: "代码探索 (Exploring)",
          elapsed_ms: cElapsed,
          progress_pct: asymptoticProgress(
            cElapsed,
            Math.round(cRemP50 * 0.35),
            96,
          ),
          eta_p50_ms: Math.round(cRemP50 * 0.35),
          eta_p80_ms: Math.round(cRemP50 * 0.55),
          eta_low_ms: Math.round(cRemP50 * 0.25),
          eta_high_ms: Math.round(cRemP50 * 0.62),
          baseline_p50_ms: 32_000,
          baseline_p80_ms: 54_000,
          is_overrun: false,
          overrun_ms: 0,
        },
        turn_progress: {
          completed_units: 1,
          estimated_total_units: 4,
          elapsed_ms: cElapsed,
          progress_pct: asymptoticProgress(cElapsed, cRemP50, 96),
          eta_p50_ms: cRemP50,
          eta_p80_ms: Math.round(cRemP50 * 1.4),
          eta_low_ms: Math.round(cRemP50 * 0.72),
          eta_high_ms: Math.round(cRemP50 * 1.5),
          pace_factor: null,
        },
        plan_items: [],
        confidence: "medium",
        bucket_level: "L2",
        sample_count: 11,
        reason_text:
          "未检测到显式计划，按 L2 仓库通用阶段统计估算探索与编码节奏",
        llm_diagnostic: null,
        similar_sessions: [],
        started_at_ms: now - cElapsed,
        last_event_at_ms: now - 900,
        subagent_count: 0,
      },
      {
        session_id: "sess_orca_ci",
        agent: "claude_code",
        host_app: "orca",
        model: "claude-sonnet-4",
        repo_id: "github.com/bernardleex526/deepdeep",
        repo_name: "deepdeep",
        cwd: "/Users/dev/worktrees/deepdeep-ci-matrix",
        branch: "chore/ci-release",
        title: "设计跨平台 Tauri 构建流水线",
        status: "running",
        archetype: "refactor",
        anomaly: null,
        retry_round: 0,
        mascot_state: "planning",
        priority_score: 50,
        is_pinned: false,
        is_demo: true,
        active_tool: "Plan",
        active_command: null,
        stage_progress: {
          mode: "implicit_phase",
          stage_kind: "planning",
          label: "方案规划 (Planning)",
          elapsed_ms: dElapsed,
          progress_pct: asymptoticProgress(
            dElapsed,
            Math.round(dRemP50 * 0.3),
            96,
          ),
          eta_p50_ms: Math.round(dRemP50 * 0.3),
          eta_p80_ms: Math.round(dRemP50 * 0.48),
          eta_low_ms: Math.round(dRemP50 * 0.2),
          eta_high_ms: Math.round(dRemP50 * 0.56),
          baseline_p50_ms: 28_000,
          baseline_p80_ms: 48_000,
          is_overrun: false,
          overrun_ms: 0,
        },
        turn_progress: {
          completed_units: 1,
          estimated_total_units: 5,
          elapsed_ms: dElapsed,
          progress_pct: asymptoticProgress(dElapsed, dRemP50, 96),
          eta_p50_ms: dRemP50,
          eta_p80_ms: Math.round(dRemP50 * 1.45),
          eta_low_ms: Math.round(dRemP50 * 0.68),
          eta_high_ms: Math.round(dRemP50 * 1.6),
          pace_factor: null,
        },
        plan_items: [],
        confidence: "low",
        bucket_level: "L3",
        sample_count: 6,
        reason_text: "CI 配置样本较少，参考同模型 L3 跨仓库先验给出宽区间估算",
        llm_diagnostic: null,
        similar_sessions: [],
        started_at_ms: now - dElapsed,
        last_event_at_ms: now - 1_500,
        subagent_count: 0,
      },
    ];
  }

  // Scenario 3: WaitingApproval preempts an active coding task
  private buildApprovalPreemptScenario(
    elapsedMs: number,
    now: number,
    emitAlerts: boolean,
  ): SessionProgressView[] {
    const cycleMs = APPROVAL_CYCLE_MS;
    const t = elapsedMs % cycleMs;
    const cycleIdx = Math.floor(elapsedMs / cycleMs);

    const manuallyApproved = this.approvedCycle === cycleIdx;
    const inApprovalWindow = t >= 3_200 && t < 20_000 && !manuallyApproved;
    const orcaDone = t >= 29_000;

    if (inApprovalWindow && emitAlerts) {
      this.maybeEmitAlert(
        `appr_wait_${cycleIdx}`,
        "sess_appr_orca",
        "waiting_approval",
        "等待审批：feat/db-migration",
        "Claude Code 请求执行数据库迁移命令，点击立即切窗确认",
      );
    }

    const orcaStatus: SessionStatus = inApprovalWindow
      ? "waiting"
      : orcaDone
        ? "done"
        : "running";
    const orcaAnomaly: AnomalyKind | null = inApprovalWindow
      ? "waiting_approval"
      : null;
    // Freeze work progress while approval is pending, regardless of wall time.
    const workMs = inApprovalWindow ? 3_200 : Math.min(t, 29_000);
    const stageMs = 19_000 + Math.round(workMs * 1.1);
    const orcaRemP50 = orcaDone ? 0 : Math.max(2_000, 58_000 - workMs * 2);
    const stagePct = orcaDone ? 100 : asymptoticProgress(stageMs, orcaRemP50, 98);

    const mainElapsed = 24_000 + Math.round(t * 1.8);
    const mainRemP50 = Math.max(15_000, 88_000 - Math.round(t * 1.6));

    return [
      {
        session_id: "sess_appr_main",
        agent: "antigravity",
        host_app: "antigravity_ide",
        model: "gemini-pro",
        repo_id: "github.com/bernardleex526/deepdeep",
        repo_name: "deepdeep",
        cwd: "/Users/dev/code/deepdeep",
        branch: "feat/dashboard-charts",
        title: "编写看板 MAE 趋势图与慢命令排行榜组件",
        status: "running",
        archetype: "feature",
        anomaly: null,
        retry_round: 0,
        mascot_state: "coding",
        priority_score: 50,
        is_pinned: false,
        is_demo: true,
        active_tool: "replace_file_content",
        active_command: null,
        stage_progress: {
          mode: "explicit_step",
          stage_kind: "coding",
          label: "2/4 绘制阶段耗时与 MAE 图表",
          step_index: 2,
          total_steps: 4,
          elapsed_ms: mainElapsed,
          progress_pct: asymptoticProgress(
            mainElapsed,
            Math.round(mainRemP50 * 0.55),
            98,
          ),
          eta_p50_ms: Math.round(mainRemP50 * 0.55),
          eta_p80_ms: Math.round(mainRemP50 * 0.72),
          eta_low_ms: Math.round(mainRemP50 * 0.4),
          eta_high_ms: Math.round(mainRemP50 * 0.78),
          baseline_p50_ms: 56_000,
          baseline_p80_ms: 88_000,
          is_overrun: false,
          overrun_ms: 0,
        },
        turn_progress: {
          completed_units: 1,
          estimated_total_units: 4,
          elapsed_ms: mainElapsed + 20_000,
          progress_pct: asymptoticProgress(mainElapsed + 20_000, mainRemP50, 98),
          eta_p50_ms: mainRemP50,
          eta_p80_ms: Math.round(mainRemP50 * 1.32),
          eta_low_ms: Math.round(mainRemP50 * 0.78),
          eta_high_ms: Math.round(mainRemP50 * 1.38),
          pace_factor: 0.96,
        },
        plan_items: [
          {
            id: "ap_m_1",
            label: "定义筛选栏状态与接口绑定",
            status: "completed",
            elapsed_ms: 20_000,
            is_added_dynamically: false,
          },
          {
            id: "ap_m_2",
            label: "绘制阶段耗时与 MAE 图表",
            status: "in_progress",
            elapsed_ms: mainElapsed,
            is_added_dynamically: false,
          },
          {
            id: "ap_m_3",
            label: "接入历史轨迹时间轴回放",
            status: "pending",
            estimated_ms: 48_000,
            is_added_dynamically: false,
          },
          {
            id: "ap_m_4",
            label: "运行类型检查与构建验证",
            status: "pending",
            estimated_ms: 20_000,
            is_added_dynamically: false,
          },
        ],
        confidence: "high",
        bucket_level: "L1",
        sample_count: 18,
        reason_text: "正常编码推进中，当前按本仓库历史 L1 节奏稳定估算",
        llm_diagnostic: null,
        similar_sessions: [],
        started_at_ms: now - (mainElapsed + 20_000),
        last_event_at_ms: now - 350,
        subagent_count: 0,
      },
      {
        session_id: "sess_appr_orca",
        agent: "claude_code",
        host_app: "orca",
        model: "claude-sonnet-4",
        repo_id: "github.com/bernardleex526/deepdeep",
        repo_name: "deepdeep",
        cwd: "/Users/dev/worktrees/deepdeep-db-migration",
        branch: "feat/db-migration",
        title: "升级 SQLite WAL 迁移脚本并验证预测快照表",
        status: orcaStatus,
        archetype: "feature",
        anomaly: orcaAnomaly,
        retry_round: 0,
        mascot_state: stageToMascot(
          orcaDone ? "done" : "verifying",
          orcaStatus,
          orcaAnomaly,
        ),
        priority_score: computePriorityScore(
          orcaStatus,
          orcaAnomaly,
          orcaRemP50,
          "high",
        ),
        is_pinned: false,
        is_demo: true,
        active_tool: inApprovalWindow
          ? "PermissionRequest"
          : orcaDone
            ? null
            : "Bash",
        active_command: orcaDone ? null : "cargo test",
        stage_progress: {
          mode: "explicit_step",
          stage_kind: orcaDone ? "done" : "verifying",
          label: inApprovalWindow
            ? "等待审批：执行迁移测试命令"
            : orcaDone
              ? "3/3 迁移测试全部通过"
              : "3/3 运行 SQLite 迁移测试",
          step_index: 3,
          total_steps: 3,
          elapsed_ms: stageMs,
          progress_pct: stagePct,
          eta_p50_ms: orcaRemP50,
          eta_p80_ms: Math.round(orcaRemP50 * 1.35),
          eta_low_ms: Math.round(orcaRemP50 * 0.75),
          eta_high_ms: Math.round(orcaRemP50 * 1.45),
          baseline_p50_ms: 38_000,
          baseline_p80_ms: 60_000,
          is_overrun: false,
          overrun_ms: 0,
        },
        turn_progress: {
          completed_units: orcaDone ? 3 : 2,
          estimated_total_units: 3,
          elapsed_ms: 64_000 + stageMs,
          progress_pct: (200 + stagePct) / 3,
          eta_p50_ms: orcaRemP50,
          eta_p80_ms: Math.round(orcaRemP50 * 1.35),
          eta_low_ms: Math.round(orcaRemP50 * 0.75),
          eta_high_ms: Math.round(orcaRemP50 * 1.45),
          pace_factor: 1.02,
        },
        plan_items: [
          {
            id: "ap_o_1",
            label: "新增 backfill_cursors 辅助表 DDL",
            status: "completed",
            elapsed_ms: 28_000,
            is_added_dynamically: false,
          },
          {
            id: "ap_o_2",
            label: "编写幂等版本升级迁移逻辑",
            status: "completed",
            elapsed_ms: 36_000,
            is_added_dynamically: false,
          },
          {
            id: "ap_o_3",
            label: "运行迁移与快照回填测试",
            status: orcaDone ? "completed" : "in_progress",
            elapsed_ms: stageMs,
            estimated_ms: 38_000,
            is_added_dynamically: false,
          },
        ],
        confidence: inApprovalWindow ? "medium" : "high",
        bucket_level: "L1",
        sample_count: 21,
        reason_text: inApprovalWindow
          ? "需要你批准执行 `cargo test --test migration_wal`，已抢占主焦点槽位（点击可模拟确认）"
          : orcaDone
            ? "审批通过并顺利跑完迁移测试！"
            : "正在执行 SQLite 迁移回归测试",
        llm_diagnostic: null,
        similar_sessions: [],
        started_at_ms: now - (64_000 + stageMs),
        last_event_at_ms: now - 500,
        subagent_count: 0,
      },
    ];
  }

  // Scenario 4: Repeated pytest failures (retry_round = 2) + conditional survival overrun recalibration
  private buildRetryOverrunScenario(
    elapsedMs: number,
    now: number,
    emitAlerts: boolean,
  ): SessionProgressView[] {
    const cycleMs = 36_000;
    const t = elapsedMs % cycleMs;
    const cycleIdx = Math.floor(elapsedMs / cycleMs);

    const isRetrying = t >= 3_600 && t < 26_000;
    const isOverrun = t >= 10_000 && t < 26_000;
    const isDone = t >= 29_000;

    if (isRetrying && emitAlerts) {
      this.maybeEmitAlert(
        `retry_alert_${cycleIdx}`,
        "sess_demo_retry",
        "retrying",
        "测试连续失败（第 2 轮修复）",
        "pytest 连续两次失败，已叠加重试惩罚并按长尾分布重估 ETA",
      );
    }

    const originalP50 = 40_000;
    const stageElapsed = isDone ? 92_000 : 22_000 + Math.round(t * 2.8);
    const overrunMs = Math.max(0, stageElapsed - originalP50);

    const stageRemP50 = isDone
      ? 0
      : isOverrun
        ? Math.round(28_000 + Math.min(26_000, overrunMs * 0.35))
        : Math.max(
            12_000,
            originalP50 - stageElapsed + (isRetrying ? 55_000 : 0),
          );

    const retryRound = t < 3_600 ? 0 : 2;
    const anomaly: AnomalyKind | null = isRetrying ? "retrying" : null;
    const status: SessionStatus = isDone ? "done" : "running";
    const confidence: ConfidenceLevel =
      isRetrying || isOverrun ? "low" : "medium";
    const stageKind: StageKind = isDone
      ? "done"
      : t >= 26_000
        ? "summarizing"
        : "verifying";

    const reasonText = isDone
      ? "第 2 轮修复后 pytest 全量通过，已完成回归总结"
      : isOverrun
        ? `已超出原预计 +${Math.round(overrunMs / 1000)}s，进入第 2 轮修复并按历史长尾分布重估（永不卡死 99%）`
        : isRetrying
          ? "连续失败进入第 2 轮修复，已叠加历史修复均值 +1m 10s"
          : "正在运行 pytest（本仓库历史 P50 40s）";

    return [
      {
        session_id: "sess_demo_retry",
        agent: "codex",
        host_app: "codex_desktop",
        model: "gpt-codex",
        repo_id: "github.com/acme/payments-api",
        repo_name: "payments-api",
        cwd: "/Users/dev/code/payments-api",
        branch: "fix/auth-token-refresh",
        title: "修复 OAuth 刷新令牌并发竞态条件",
        status,
        archetype: "bugfix",
        anomaly,
        retry_round: retryRound,
        mascot_state: stageToMascot(stageKind, status, anomaly),
        priority_score: computePriorityScore(
          status,
          anomaly,
          stageRemP50,
          confidence,
        ),
        is_pinned: false,
        is_demo: true,
        active_tool: isDone ? null : "shell",
        active_command:
          isDone || stageKind === "summarizing" ? null : "pytest",
        stage_progress: {
          mode: "implicit_phase",
          stage_kind: stageKind,
          label: isDone
            ? "验证通过并完成总结"
            : isRetrying
              ? "测试验证 · 第 2 轮修复 (Retrying)"
              : stageKind === "summarizing"
                ? "汇总说明 (Summarizing)"
                : "测试验证 (Verifying)",
          elapsed_ms: stageElapsed,
          progress_pct: isDone
            ? 100
            : asymptoticProgress(stageElapsed, stageRemP50, 96),
          eta_p50_ms: stageRemP50,
          eta_p80_ms: Math.round(stageRemP50 * 1.55),
          eta_low_ms: Math.round(stageRemP50 * 0.65),
          eta_high_ms: Math.round(stageRemP50 * 1.75),
          baseline_p50_ms: originalP50,
          baseline_p80_ms: 68_000,
          is_overrun: isOverrun,
          overrun_ms: overrunMs,
        },
        turn_progress: {
          completed_units: isDone ? 5 : isRetrying ? 3 : 4,
          estimated_total_units: 5,
          elapsed_ms: stageElapsed + 65_000,
          progress_pct: isDone
            ? 100
            : asymptoticProgress(
                stageElapsed + 65_000,
                stageRemP50 + (isDone ? 0 : 12_000),
                96,
              ),
          eta_p50_ms: isDone ? 0 : stageRemP50 + 12_000,
          eta_p80_ms: isDone ? 0 : Math.round((stageRemP50 + 12_000) * 1.5),
          eta_low_ms: isDone ? 0 : Math.round((stageRemP50 + 12_000) * 0.68),
          eta_high_ms: isDone ? 0 : Math.round((stageRemP50 + 12_000) * 1.7),
          pace_factor: 1.68,
        },
        plan_items: [
          {
            id: "rt_1",
            label: "定位令牌并发刷新锁缺失",
            status: "completed",
            elapsed_ms: 28_000,
            is_added_dynamically: false,
          },
          {
            id: "rt_2",
            label: "引入分布式防重入刷新锁",
            status: "completed",
            elapsed_ms: 37_000,
            is_added_dynamically: false,
          },
          {
            id: "rt_3",
            label: "运行 pytest 并发回归测试",
            status: isDone
              ? "completed"
              : isRetrying
                ? "failed"
                : "in_progress",
            elapsed_ms: stageElapsed,
            estimated_ms: 40_000,
            is_added_dynamically: false,
          },
          {
            id: "rt_4",
            label: "补充重试边界用例（计划动态新增）",
            status: isDone ? "completed" : "pending",
            estimated_ms: 32_000,
            is_added_dynamically: true,
          },
        ],
        confidence,
        bucket_level: "L2",
        sample_count: 14,
        reason_text: reasonText,
        llm_diagnostic: isRetrying
          ? "检测到 test_concurrent_refresh 在时钟 mock 断言处连续报错，Agent 正在调整 fixture 隔离。"
          : null,
        similar_sessions: [],
        started_at_ms: now - (stageElapsed + 65_000),
        last_event_at_ms: now - 500,
        subagent_count: 0,
      },
    ];
  }

  // Scenario 5: Silence beyond threshold -> Stalled warning -> Smooth recovery
  private buildStalledRecoveryScenario(
    elapsedMs: number,
    now: number,
    emitAlerts: boolean,
  ): SessionProgressView[] {
    const cycleMs = 34_000;
    const t = elapsedMs % cycleMs;
    const cycleIdx = Math.floor(elapsedMs / cycleMs);

    const isStalled = t >= 3_600 && t < 17_000;
    const isRecovered = t >= 17_000 && t < 27_000;
    const isDone = t >= 27_000;

    if (isStalled && emitAlerts) {
      this.maybeEmitAlert(
        `stalled_alert_${cycleIdx}`,
        "sess_demo_stalled",
        "stalled",
        "疑似卡住：refactor/watcher-tail",
        "已超过 75s 无新事件输出，点击可立即跳转终端排查",
      );
    }

    const silenceMs = isStalled ? 62_000 + Math.round((t - 3_600) * 2.5) : 400;
    const status: SessionStatus = isStalled
      ? "stalled"
      : isDone
        ? "done"
        : "running";
    const anomaly: AnomalyKind | null = isStalled ? "stalled" : null;
    const stageKind: StageKind = isDone
      ? "done"
      : isRecovered
        ? "verifying"
        : "coding";
    const stageElapsed = isDone ? 118_000 : 42_000 + Math.round(t * 2.2);
    const stageRemP50 = isDone
      ? 0
      : isStalled
        ? 65_000
        : Math.max(4_000, Math.round((27_000 - t) * 2.0));
    const confidence: ConfidenceLevel = isStalled ? "low" : "medium";

    const reasonText = isDone
      ? "已从长时间静默中恢复并顺利通过编译检查！"
      : isStalled
        ? `已静默 ${Math.round(silenceMs / 1000)}s（超出本仓库动态静默阈值 60s），可能阻塞在网络请求或交互提示`
        : isRecovered
          ? "收到新事件 `cargo check`，已解除卡死预警并恢复正常跟踪"
          : "正在重构文件监听字节偏移增量 tail 逻辑";

    return [
      {
        session_id: "sess_demo_stalled",
        agent: "claude_code",
        host_app: "terminal",
        model: "claude-sonnet-4",
        repo_id: "github.com/bernardleex526/deepdeep",
        repo_name: "deepdeep",
        cwd: "/Users/dev/code/deepdeep",
        branch: "refactor/watcher-tail",
        title: "重构增量文件监听器的 inode 轮换处理",
        status,
        archetype: "refactor",
        anomaly,
        retry_round: 0,
        mascot_state: stageToMascot(stageKind, status, anomaly),
        priority_score: computePriorityScore(
          status,
          anomaly,
          stageRemP50,
          confidence,
        ),
        is_pinned: false,
        is_demo: true,
        active_tool: isDone ? null : isRecovered ? "Bash" : "Edit",
        active_command: isRecovered ? "cargo check" : null,
        stage_progress: {
          mode: "implicit_phase",
          stage_kind: stageKind,
          label: isDone
            ? "已完成重构与编译检查"
            : isStalled
              ? "疑似卡死 · 等待响应 (Stalled)"
              : isRecovered
                ? "恢复验证 (Verifying)"
                : "代码重构 (Coding)",
          elapsed_ms: stageElapsed,
          progress_pct: isDone
            ? 100
            : asymptoticProgress(stageElapsed, stageRemP50, 96),
          eta_p50_ms: stageRemP50,
          eta_p80_ms: Math.round(stageRemP50 * 1.6),
          eta_low_ms: Math.round(stageRemP50 * 0.65),
          eta_high_ms: Math.round(stageRemP50 * 1.85),
          baseline_p50_ms: 48_000,
          baseline_p80_ms: 78_000,
          is_overrun: isStalled,
          overrun_ms: isStalled ? Math.max(0, stageElapsed - 48_000) : 0,
        },
        turn_progress: {
          completed_units: isDone ? 4 : isRecovered ? 3 : 2,
          estimated_total_units: 4,
          elapsed_ms: stageElapsed + 24_000,
          progress_pct: isDone
            ? 100
            : asymptoticProgress(stageElapsed + 24_000, stageRemP50, 96),
          eta_p50_ms: stageRemP50,
          eta_p80_ms: Math.round(stageRemP50 * 1.55),
          eta_low_ms: Math.round(stageRemP50 * 0.65),
          eta_high_ms: Math.round(stageRemP50 * 1.8),
          pace_factor: null,
        },
        plan_items: [],
        confidence,
        bucket_level: "L2",
        sample_count: 10,
        reason_text: reasonText,
        llm_diagnostic: isStalled
          ? "超过 60s 未捕获新工具调用，建议检查终端是否卡在外部拉取或代理超时。"
          : null,
        similar_sessions: [],
        started_at_ms: now - (stageElapsed + 24_000),
        last_event_at_ms: now - silenceMs,
        subagent_count: 0,
      },
    ];
  }
}

// ============================================================================
// Rich Mock History Dataset (for Dashboard Analytics & Replay in Browser Mode)
// ============================================================================

function buildMockHistoryEntries(): MockHistoryEntry[] {
  const now = Date.now();
  const seeds: Array<{
    id: string;
    agent: AgentKind;
    host: HostApp;
    model: string;
    repo: string;
    branch: string;
    title: string;
    archetype: "qa" | "bugfix" | "feature" | "refactor";
    retryRounds: number;
    daysAgo: number;
    durationMs: number;
    cmd: string;
  }> = [
    {
      id: "hist_sess_01",
      agent: "claude_code",
      host: "orca",
      model: "claude-sonnet-4",
      repo: "github.com/bernardleex526/deepdeep",
      branch: "feat/cmd-norm",
      title: "补全命令归一化与 P50/P80 滑动窗口",
      archetype: "feature",
      retryRounds: 0,
      daysAgo: 0.4,
      durationMs: 142_000,
      cmd: "cargo test",
    },
    {
      id: "hist_sess_02",
      agent: "codex",
      host: "codex_desktop",
      model: "gpt-codex",
      repo: "github.com/bernardleex526/deepdeep",
      branch: "feat/fsm-hysteresis",
      title: "实现双层阶段状态机防抖滞后规则",
      archetype: "feature",
      retryRounds: 1,
      daysAgo: 1.2,
      durationMs: 168_000,
      cmd: "cargo test",
    },
    {
      id: "hist_sess_03",
      agent: "antigravity",
      host: "antigravity_ide",
      model: "gemini-pro",
      repo: "github.com/bernardleex526/deepdeep",
      branch: "feat/hud-design",
      title: "搭建深潜鲸鱼娘 HUD 悬浮胶囊与状态动画",
      archetype: "feature",
      retryRounds: 0,
      daysAgo: 2.1,
      durationMs: 194_000,
      cmd: "pnpm build",
    },
    {
      id: "hist_sess_04",
      agent: "claude_code",
      host: "terminal",
      model: "claude-sonnet-4",
      repo: "github.com/acme/payments-api",
      branch: "fix/webhook-sig",
      title: "修复 Stripe Webhook 签名重放窗口边界 Bug",
      archetype: "bugfix",
      retryRounds: 2,
      daysAgo: 3.0,
      durationMs: 245_000,
      cmd: "pytest",
    },
    {
      id: "hist_sess_05",
      agent: "codex",
      host: "orca",
      model: "gpt-codex",
      repo: "github.com/acme/payments-api",
      branch: "refactor/ledger-lock",
      title: "重构账本扣款事务锁并补充并发压测",
      archetype: "refactor",
      retryRounds: 1,
      daysAgo: 4.5,
      durationMs: 215_000,
      cmd: "pytest",
    },
    {
      id: "hist_sess_06",
      agent: "antigravity",
      host: "antigravity_app",
      model: "gemini-pro",
      repo: "github.com/acme/web-studio",
      branch: "feat/timeline-zoom",
      title: "实现时间轴缩放与键盘微调快捷键",
      archetype: "feature",
      retryRounds: 0,
      daysAgo: 6.2,
      durationMs: 132_000,
      cmd: "npm run lint",
    },
    {
      id: "hist_sess_07",
      agent: "claude_code",
      host: "orca",
      model: "claude-sonnet-4",
      repo: "github.com/bernardleex526/deepdeep",
      branch: "feat/sqlite-wal",
      title: "落地 SQLite WAL 批量异步写入与迁移脚本",
      archetype: "feature",
      retryRounds: 0,
      daysAgo: 8.0,
      durationMs: 176_000,
      cmd: "cargo clippy",
    },
    {
      id: "hist_sess_08",
      agent: "claude_code",
      host: "terminal",
      model: "claude-sonnet-4",
      repo: "github.com/acme/web-studio",
      branch: "qa/perf-audit",
      title: "排查首屏渲染长任务并给出优化清单",
      archetype: "qa",
      retryRounds: 0,
      daysAgo: 11.4,
      durationMs: 88_000,
      cmd: "pnpm build",
    },
  ];

  return seeds.map((seed, idx) => {
    const startedAt = Math.round(now - seed.daysAgo * 86_400_000);
    const endedAt = startedAt + seed.durationMs;
    const turnId = `${seed.id}_turn_1`;

    const dExplore = Math.round(seed.durationMs * 0.16);
    const dPlan = Math.round(seed.durationMs * 0.12);
    const dCode = Math.round(seed.durationMs * 0.36);
    const dVerify = Math.round(seed.durationMs * 0.27);
    const dSummary = seed.durationMs - dExplore - dPlan - dCode - dVerify;

    const t1 = startedAt + dExplore;
    const t2 = t1 + dPlan;
    const t3 = t2 + dCode;
    const t4 = t3 + dVerify;

    const summary: SessionSummary = {
      session_id: seed.id,
      agent: seed.agent,
      host_app: seed.host,
      model: seed.model,
      repo_id: seed.repo,
      branch: seed.branch,
      title: seed.title,
      status: "done",
      turn_count: 1,
      retry_rounds: seed.retryRounds,
      duration_ms: seed.durationMs,
      started_at_ms: startedAt,
      ended_at_ms: endedAt,
      is_backfilled: idx >= 5,
    };

    const planItems: PlanItem[] = [
      {
        id: `${seed.id}_p1`,
        label: "调研相关模块与调用链",
        status: "completed",
        elapsed_ms: dExplore,
        is_added_dynamically: false,
      },
      {
        id: `${seed.id}_p2`,
        label: "确认修改方案与边界条件",
        status: "completed",
        elapsed_ms: dPlan,
        is_added_dynamically: false,
      },
      {
        id: `${seed.id}_p3`,
        label: "编写核心实现与单元测试",
        status: "completed",
        elapsed_ms: dCode,
        is_added_dynamically: false,
      },
      {
        id: `${seed.id}_p4`,
        label: `运行 ${seed.cmd} 验证回归`,
        status: "completed",
        elapsed_ms: dVerify,
        is_added_dynamically: false,
      },
    ];

    const turns: TurnRecord[] = [
      {
        turn_id: turnId,
        session_id: seed.id,
        turn_index: 1,
        prompt_summary: seed.title,
        archetype: seed.archetype,
        complexity_factor: 1.0,
        plan_mode: "explicit",
        plan_items: planItems,
        retry_rounds: seed.retryRounds,
        started_at_ms: startedAt,
        ended_at_ms: endedAt,
        duration_ms: seed.durationMs,
        outcome: "completed",
      },
    ];

    const baseSpanId = idx * 10 + 1;
    const stageSpans: StageSpanRecord[] = [
      {
        span_id: baseSpanId,
        turn_id: turnId,
        session_id: seed.id,
        stage_kind: "exploring",
        stage_label: "代码探索",
        step_index: 1,
        retry_round: 0,
        started_at_ms: startedAt,
        ended_at_ms: t1,
        duration_ms: dExplore,
        tool_count: 4,
        fail_count: 0,
      },
      {
        span_id: baseSpanId + 1,
        turn_id: turnId,
        session_id: seed.id,
        stage_kind: "planning",
        stage_label: "方案规划",
        step_index: 2,
        retry_round: 0,
        started_at_ms: t1,
        ended_at_ms: t2,
        duration_ms: dPlan,
        tool_count: 1,
        fail_count: 0,
      },
      {
        span_id: baseSpanId + 2,
        turn_id: turnId,
        session_id: seed.id,
        stage_kind: "coding",
        stage_label: "代码实现",
        step_index: 3,
        retry_round: 0,
        started_at_ms: t2,
        ended_at_ms: t3,
        duration_ms: dCode,
        tool_count: 6,
        fail_count: 0,
      },
      {
        span_id: baseSpanId + 3,
        turn_id: turnId,
        session_id: seed.id,
        stage_kind: "verifying",
        stage_label: `验证 (${seed.cmd})`,
        step_index: 4,
        retry_round: seed.retryRounds,
        started_at_ms: t3,
        ended_at_ms: t4,
        duration_ms: dVerify,
        tool_count: 1 + seed.retryRounds,
        fail_count: seed.retryRounds,
      },
      {
        span_id: baseSpanId + 4,
        turn_id: turnId,
        session_id: seed.id,
        stage_kind: "summarizing",
        stage_label: "结果总结",
        step_index: 5,
        retry_round: seed.retryRounds,
        started_at_ms: t4,
        ended_at_ms: endedAt,
        duration_ms: dSummary,
        tool_count: 0,
        fail_count: 0,
      },
    ];

    const events: EventRecord[] = [
      {
        event_id: `${seed.id}_ev_1`,
        session_id: seed.id,
        turn_id: turnId,
        event_type: "prompt_submit",
        ingest_channel: "transcript",
        summary: seed.title,
        payload_json: { branch: seed.branch },
        timestamp_ms: startedAt,
      },
      {
        event_id: `${seed.id}_ev_2`,
        session_id: seed.id,
        turn_id: turnId,
        event_type: "tool_end",
        ingest_channel: "transcript",
        raw_tool: "Grep",
        summary: "检索目标模块定义与测试文件",
        payload_json: { matches: 12 },
        timestamp_ms: t1,
        duration_ms: dExplore,
      },
      {
        event_id: `${seed.id}_ev_3`,
        session_id: seed.id,
        turn_id: turnId,
        event_type: "plan_update",
        ingest_channel: "transcript",
        raw_tool: "TodoWrite",
        summary: "写入 4 步显式执行计划",
        payload_json: { total_steps: 4 },
        timestamp_ms: t2,
        duration_ms: dPlan,
      },
      {
        event_id: `${seed.id}_ev_4`,
        session_id: seed.id,
        turn_id: turnId,
        event_type: "tool_end",
        ingest_channel: "hook",
        raw_tool: "Edit",
        summary: "完成核心实现与单测更新",
        payload_json: { files_changed: 3 },
        timestamp_ms: t3,
        duration_ms: dCode,
      },
      {
        event_id: `${seed.id}_ev_5`,
        session_id: seed.id,
        turn_id: turnId,
        event_type: "tool_end",
        ingest_channel: "hook",
        raw_tool: "Bash",
        command_sig: seed.cmd,
        summary: `执行 ${seed.cmd} 全部通过`,
        payload_json: { exit_code: 0, retry_rounds: seed.retryRounds },
        timestamp_ms: t4,
        duration_ms: dVerify,
      },
      {
        event_id: `${seed.id}_ev_6`,
        session_id: seed.id,
        turn_id: turnId,
        event_type: "turn_stop",
        ingest_channel: "hook",
        summary: "本轮任务交付完成",
        payload_json: { outcome: "completed" },
        timestamp_ms: endedAt,
        duration_ms: dSummary,
      },
    ];

    const predictions: PredictionSnapshotRecord[] = [
      {
        snapshot_id: idx * 3 + 1,
        session_id: seed.id,
        turn_id: turnId,
        span_id: baseSpanId + 2,
        scope: "turn",
        bucket_level: "L1" as BucketLevel,
        confidence: "high",
        elapsed_ms: dExplore + dPlan,
        pred_p50_ms: Math.round((seed.durationMs - dExplore - dPlan) * 0.94),
        pred_p80_ms: Math.round((seed.durationMs - dExplore - dPlan) * 1.24),
        pred_low_ms: Math.round((seed.durationMs - dExplore - dPlan) * 0.76),
        pred_high_ms: Math.round((seed.durationMs - dExplore - dPlan) * 1.3),
        reason_text: "命中 L1 本仓库个性化基线",
        actual_remaining_ms: seed.durationMs - dExplore - dPlan,
        created_at_ms: t2,
      },
      {
        snapshot_id: idx * 3 + 2,
        session_id: seed.id,
        turn_id: turnId,
        span_id: baseSpanId + 3,
        scope: "stage",
        bucket_level: "L1" as BucketLevel,
        confidence: "high",
        elapsed_ms: 4_000,
        pred_p50_ms: Math.max(5_000, dVerify - 6_000),
        pred_p80_ms: Math.round(dVerify * 1.18),
        pred_low_ms: Math.round(dVerify * 0.72),
        pred_high_ms: Math.round(dVerify * 1.26),
        reason_text: `正在运行 ${seed.cmd}，参考仓库历史命令分布`,
        actual_remaining_ms: Math.max(1_000, dVerify - 4_000),
        created_at_ms: t3 + 4_000,
      },
    ];

    return {
      summary,
      turns,
      stage_spans: stageSpans,
      events,
      predictions,
    };
  });
}

let browserEngine: BrowserDemoEngine | undefined;
function demoEngine() {
  return browserEngine ??= new BrowserDemoEngine();
}

/** Advances the browser standalone demo clock deterministically (useful in tests & previews). */
export function tickBrowserDemo(deltaMs = 1000): HudSnapshot {
  return demoEngine().tick(deltaMs);
}

/** Resets the browser standalone demo engine to clean defaults (useful in unit tests). */
export function resetBrowserDemoEngine(): void {
  demoEngine().reset();
}

// ============================================================================
// Public Tauri Command Wrappers (DESIGN.md Section 9.1)
// ============================================================================

export async function getHudSnapshot(): Promise<HudSnapshot> {
  if (!isTauriRuntime()) {
    return demoEngine().getSnapshot();
  }
  return invoke<HudSnapshot>("get_hud_snapshot");
}

export async function pinSession(sessionId: string | null): Promise<void> {
  if (!isTauriRuntime()) {
    demoEngine().pinSession(sessionId);
    return;
  }
  await invoke<void>("pin_session", { sessionId });
}

export async function dismissSession(sessionId: string): Promise<void> {
  if (!isTauriRuntime()) {
    demoEngine().dismissSession(sessionId);
    return;
  }
  await invoke<void>("dismiss_session", { sessionId });
}

export async function focusSessionWindow(
  sessionId: string,
): Promise<FocusResult> {
  if (!isTauriRuntime()) {
    return demoEngine().focusSessionWindow(sessionId);
  }
  return invoke<FocusResult>("focus_session_window", { sessionId });
}

export async function setHudMode(mode: HudMode): Promise<void> {
  if (!isTauriRuntime()) {
    demoEngine().setHudMode(mode);
    return;
  }
  await invoke<void>("set_hud_mode", { mode });
}

export async function getArchiveSize(): Promise<number> {
  if (!isTauriRuntime()) return DEMO_ARCHIVE_BYTES;
  return invoke<number>("get_archive_size");
}

export async function getAnalytics(
  filter: AnalyticsFilter = {},
): Promise<AnalyticsReport> {
  if (!isTauriRuntime()) {
    return demoEngine().getAnalytics(filter);
  }
  return invoke<AnalyticsReport>("get_analytics", { filter });
}

export async function listHistorySessions(
  query: HistoryQuery = {},
): Promise<PagedSessions> {
  if (!isTauriRuntime()) {
    return demoEngine().listHistorySessions(query);
  }
  return invoke<PagedSessions>("list_history_sessions", { query });
}

export async function getSessionTrace(
  sessionId: string,
): Promise<SessionTrace> {
  if (!isTauriRuntime()) {
    return demoEngine().getSessionTrace(sessionId);
  }
  return invoke<SessionTrace>("get_session_trace", { sessionId });
}

export async function retrainBaseline(): Promise<RetrainSummary> {
  if (!isTauriRuntime()) {
    return demoEngine().retrainBaseline();
  }
  return invoke<RetrainSummary>("retrain_baseline");
}

export async function installHooks(
  target: HookTarget,
): Promise<HookInstallResult> {
  if (!isTauriRuntime()) {
    return demoEngine().installHooks(target);
  }
  return invoke<HookInstallResult>("install_hooks", { target });
}

export async function uninstallHooks(
  target: HookTarget,
): Promise<HookInstallResult> {
  if (!isTauriRuntime()) {
    return demoEngine().uninstallHooks(target);
  }
  return invoke<HookInstallResult>("uninstall_hooks", { target });
}

export async function listSkins(): Promise<SkinManifest[]> {
  if (!isTauriRuntime()) {
    return demoEngine().listSkins();
  }
  return invoke<SkinManifest[]>("list_skins");
}

export async function importSkinPack(path: string): Promise<SkinManifest> {
  if (!isTauriRuntime()) {
    return demoEngine().importSkinPack(path);
  }
  return invoke<SkinManifest>("import_skin_pack", { path });
}

export async function setActiveSkin(skinId: string): Promise<SkinManifest> {
  if (!isTauriRuntime()) {
    return demoEngine().setActiveSkin(skinId);
  }
  return invoke<SkinManifest>("set_active_skin", { skinId });
}

export async function getSettings(): Promise<AppSettings> {
  if (!isTauriRuntime()) {
    return demoEngine().getSettings();
  }
  return invoke<AppSettings>("get_settings");
}

export async function updateSettings(
  patch: SettingsPatch,
): Promise<AppSettings> {
  if (!isTauriRuntime()) {
    return demoEngine().updateSettings(patch);
  }
  return invoke<AppSettings>("update_settings", { patch });
}

export async function exportArchive(path: string): Promise<ArchiveOpResult> {
  if (!isTauriRuntime()) {
    return demoEngine().exportArchive(path);
  }
  return invoke<ArchiveOpResult>("export_archive", { path });
}

export async function importArchive(path: string): Promise<ArchiveOpResult> {
  if (!isTauriRuntime()) {
    return demoEngine().importArchive(path);
  }
  return invoke<ArchiveOpResult>("import_archive", { path });
}

export async function setDemoMode(
  enabled: boolean,
  scenario?: DemoScenario,
): Promise<void> {
  if (!isTauriRuntime()) {
    demoEngine().setDemoMode(enabled, scenario);
    return;
  }
  await invoke<void>("set_demo_mode", { enabled, scenario });
}

export async function openDashboardWindow(
  tab?: string,
  sessionId?: string,
): Promise<void> {
  if (!isTauriRuntime()) {
    if (typeof window !== "undefined") {
      window.dispatchEvent(
        new CustomEvent("deepdeep:open_dashboard", {
          detail: { tab, sessionId },
        }),
      );
    }
    return;
  }
  await invoke<void>("open_dashboard_window", { tab, sessionId });
}

// ============================================================================
// Public Tauri Event Subscriptions (DESIGN.md Section 9.2)
// ============================================================================

export async function subscribeEvent<K extends TauriEventName>(
  event: K,
  handler: (payload: TauriEventPayloads[K]) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return demoEngine().subscribe(event, handler);
  }
  return listen<TauriEventPayloads[K]>(event, (ev) => {
    handler(ev.payload);
  });
}

export function onHudStateUpdated(
  handler: (snapshot: HudSnapshot) => void,
): Promise<UnlistenFn> {
  return subscribeEvent(TAURI_EVENTS.HUD_STATE_UPDATED, handler);
}

export function onHudAlert(
  handler: (alert: HudAlert) => void,
): Promise<UnlistenFn> {
  return subscribeEvent(TAURI_EVENTS.HUD_ALERT, handler);
}

export function onBackfillProgress(
  handler: (progress: BackfillProgress) => void,
): Promise<UnlistenFn> {
  return subscribeEvent(TAURI_EVENTS.BACKFILL_PROGRESS, handler);
}

export function onSkinChanged(
  handler: (event: SkinChangedEvent) => void,
): Promise<UnlistenFn> {
  return subscribeEvent(TAURI_EVENTS.SKIN_CHANGED, handler);
}
