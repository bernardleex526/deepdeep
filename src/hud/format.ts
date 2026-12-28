/**
 * DeepDeep HUD Formatting, Palette & Speech Bubble Helpers
 */

import {
  agentKindKey,
  formatAgentLabel,
  formatHostLabel,
  type AgentKind,
  type BucketLevel,
  type ConfidenceLevel,
  type MascotState,
  type SessionProgressView,
  type SkinManifest,
  type StageKind,
} from "../types/ipc";

/** Formats milliseconds into compact human-readable duration (e.g. `38s`, `1m 20s`, `12m`). */
export function formatDurationShort(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0s";
  const totalSec = Math.round(ms / 1000);
  if (totalSec < 1) return "<1s";
  if (totalSec < 60) return `${totalSec}s`;
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  if (mins >= 60) {
    const hrs = Math.floor(mins / 60);
    const remMins = mins % 60;
    return remMins > 0 ? `${hrs}h ${remMins}m` : `${hrs}h`;
  }
  if (secs === 0 || mins >= 10) return `${mins}m`;
  return `${mins}m ${secs}s`;
}

/** Formats milliseconds into compact minute/second range token (e.g. `40s`, `1m`, `2.5m`). */
function formatRangeEdge(ms: number): string {
  const sec = Math.max(1, Math.round(ms / 1000));
  if (sec < 60) return `${sec}s`;
  const mins = sec / 60;
  if (mins < 10) {
    const roundedHalf = Math.round(mins * 2) / 2;
    return Number.isInteger(roundedHalf) ? `${roundedHalf}m` : `${roundedHalf.toFixed(1)}m`;
  }
  return `${Math.round(mins)}m`;
}

export interface FormattedEta {
  primary: string;
  rangeTooltip: string;
  overrunBadge: string | null;
}

/**
 * Produces honest ETA presentation per DESIGN.md Section 5.4:
 * - `high`: `约 1m 20s` (with interval tooltip `1m–1m 50s`)
 * - `medium`: `1–2.5m` (short honest range)
 * - `low`: `2–5m · 校准中` (wide honest range + calibrating badge)
 * - `done`: `已完成`
 */
export function formatHonestEta(
  etaP50Ms: number,
  etaLowMs: number,
  etaHighMs: number,
  confidence: ConfidenceLevel,
  isOverrun: boolean,
  overrunMs: number,
  isDone: boolean,
): FormattedEta {
  if (isDone) {
    return {
      primary: "已完成",
      rangeTooltip: "任务已确认结束",
      overrunBadge: null,
    };
  }

  const low = Math.max(1_000, Math.min(etaLowMs, etaP50Ms));
  const high = Math.max(low + 2_000, etaHighMs);
  const lowStr = formatRangeEdge(low);
  const highStr = formatRangeEdge(high);
  const rangeStr = lowStr === highStr ? `约 ${highStr}` : `${lowStr}–${highStr}`;
  const overrunBadge = isOverrun
    ? overrunMs >= 1_000
      ? `重估 +${Math.round(overrunMs / 1000)}s`
      : "重估中"
    : null;

  if (confidence === "high") {
    return {
      primary: `约 ${formatDurationShort(etaP50Ms)}`,
      rangeTooltip: `预计区间 ${rangeStr}（高置信）`,
      overrunBadge,
    };
  }

  if (confidence === "medium") {
    return {
      primary: rangeStr,
      rangeTooltip: `中位数 ${formatDurationShort(etaP50Ms)} · 区间 ${rangeStr}（中置信）`,
      overrunBadge,
    };
  }

  return {
    primary: `${rangeStr} · 校准中`,
    rangeTooltip: `中位数 ${formatDurationShort(etaP50Ms)} · 区间 ${rangeStr}（低置信/重校准）`,
    overrunBadge,
  };
}

export function formatRelativeTime(timestampMs: number, nowMs = Date.now()): string {
  const diffSec = Math.max(0, Math.round((nowMs - timestampMs) / 1000));
  if (diffSec < 60) return "刚刚";
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return `${mins} 分钟前`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours} 小时前`;
  const days = Math.floor(hours / 24);
  return `${days} 天前`;
}

export interface SessionPalette {
  barClass: string;
  secondaryBarClass: string;
  dotClass: string;
  badgeClass: string;
  ringClass: string;
  accentHex: string;
  statusLabel: string;
  pulse: boolean;
}

export function getSessionPalette(session: SessionProgressView): SessionPalette {
  if (session.anomaly === "waiting_approval" || session.status === "waiting") {
    return {
      barClass: "bg-gradient-to-r from-amber-500 via-amber-400 to-yellow-300",
      secondaryBarClass: "bg-amber-400/55",
      dotClass: "bg-amber-400",
      badgeClass: "bg-amber-500/15 text-amber-200 ring-1 ring-amber-400/35",
      ringClass: "ring-1 ring-amber-400/45 shadow-[0_12px_36px_-10px_rgba(245,158,11,0.38)]",
      accentHex: "#f59e0b",
      statusLabel: "等待审批",
      pulse: true,
    };
  }

  if (session.anomaly === "stalled" || session.status === "stalled") {
    return {
      barClass: "bg-gradient-to-r from-rose-500 via-orange-400 to-amber-400",
      secondaryBarClass: "bg-rose-400/50",
      dotClass: "bg-rose-400",
      badgeClass: "bg-rose-500/15 text-rose-200 ring-1 ring-rose-400/35",
      ringClass: "ring-1 ring-rose-400/40 shadow-[0_12px_36px_-10px_rgba(251,113,133,0.34)]",
      accentHex: "#fb7185",
      statusLabel: "疑似卡住",
      pulse: true,
    };
  }

  if (session.anomaly === "retrying") {
    return {
      barClass: "bg-gradient-to-r from-orange-500 via-rose-400 to-amber-300",
      secondaryBarClass: "bg-orange-400/55",
      dotClass: "bg-orange-400",
      badgeClass: "bg-orange-500/15 text-orange-200 ring-1 ring-orange-400/35",
      ringClass: "ring-1 ring-orange-400/40 shadow-[0_12px_36px_-10px_rgba(249,115,22,0.32)]",
      accentHex: "#f97316",
      statusLabel: `重试 ×${Math.max(1, session.retry_round)}`,
      pulse: false,
    };
  }

  if (session.status === "done" || session.stage_progress.stage_kind === "done") {
    return {
      barClass: "bg-gradient-to-r from-sky-400 via-cyan-300 to-teal-200",
      secondaryBarClass: "bg-sky-300/70",
      dotClass: "bg-sky-300",
      badgeClass: "bg-sky-400/20 text-sky-100 ring-1 ring-sky-300/40",
      ringClass: "ring-1 ring-sky-300/45 shadow-[0_12px_36px_-10px_rgba(56,189,248,0.38)]",
      accentHex: "#7dd3fc",
      statusLabel: "已完成",
      pulse: false,
    };
  }

  if (session.stage_progress.stage_kind === "verifying") {
    return {
      barClass: "bg-gradient-to-r from-emerald-500 via-teal-400 to-cyan-300",
      secondaryBarClass: "bg-emerald-400/50",
      dotClass: "bg-emerald-400",
      badgeClass: "bg-emerald-500/15 text-emerald-200 ring-1 ring-emerald-400/30",
      ringClass: "ring-1 ring-white/12 shadow-[0_14px_38px_-10px_rgba(2,12,28,0.85)]",
      accentHex: "#34d399",
      statusLabel: "测试验证",
      pulse: false,
    };
  }

  if (session.stage_progress.stage_kind === "exploring") {
    return {
      barClass: "bg-gradient-to-r from-cyan-500 via-sky-400 to-cyan-200",
      secondaryBarClass: "bg-cyan-400/45",
      dotClass: "bg-cyan-400",
      badgeClass: "bg-cyan-500/15 text-cyan-200 ring-1 ring-cyan-400/30",
      ringClass: "ring-1 ring-white/12 shadow-[0_14px_38px_-10px_rgba(2,12,28,0.85)]",
      accentHex: "#22d3ee",
      statusLabel: "探索定位",
      pulse: false,
    };
  }

  return {
    barClass: "bg-gradient-to-r from-sky-500 via-cyan-400 to-sky-300",
    secondaryBarClass: "bg-sky-400/45",
    dotClass: "bg-sky-400",
    badgeClass: "bg-sky-500/15 text-sky-200 ring-1 ring-sky-400/30",
    ringClass: "ring-1 ring-white/12 shadow-[0_14px_38px_-10px_rgba(2,12,28,0.85)]",
    accentHex: "#38bdf8",
    statusLabel: "执行中",
    pulse: false,
  };
}

export function formatHostBranchTag(session: SessionProgressView): string {
  const host = formatHostLabel(session.host_app);
  if (session.branch) {
    return session.host_app === "orca" || session.host_app === "terminal"
      ? `${host} · ${session.branch}`
      : `${host} · ${session.branch}`;
  }
  if (session.repo_name) {
    return `${host} · ${session.repo_name}`;
  }
  return host;
}

export function formatAgentShortCode(agent: AgentKind): string {
  const key = agentKindKey(agent);
  switch (key) {
    case "claude_code":
      return "CC";
    case "codex":
      return "CX";
    case "antigravity":
      return "AG";
    case "gemini_cli":
      return "GM";
    case "open_code":
      return "OC";
    default:
      return key.slice(0, 2).toUpperCase();
  }
}

export function getAgentChipStyle(agent: AgentKind): {
  label: string;
  short: string;
  className: string;
} {
  const key = agentKindKey(agent);
  const label = formatAgentLabel(agent);
  const short = formatAgentShortCode(agent);
  switch (key) {
    case "claude_code":
      return {
        label,
        short,
        className: "bg-amber-400/15 text-amber-200 ring-1 ring-amber-300/30",
      };
    case "codex":
      return {
        label,
        short,
        className: "bg-emerald-400/15 text-emerald-200 ring-1 ring-emerald-300/30",
      };
    case "antigravity":
      return {
        label,
        short,
        className: "bg-sky-400/15 text-sky-200 ring-1 ring-sky-300/30",
      };
    default:
      return {
        label,
        short,
        className: "bg-slate-400/15 text-slate-200 ring-1 ring-slate-300/25",
      };
  }
}

export function formatBucketLabel(level: BucketLevel): string {
  switch (level) {
    case "L1":
      return "L1 本仓库个性化";
    case "L2":
      return "L2 本仓库通用阶段";
    case "L3":
      return "L3 跨仓库同模型";
    case "L4":
      return "L4 任务原型统计";
    case "L5":
      return "L5 全局冷启动先验";
  }
}

export function formatConfidenceMeta(level: ConfidenceLevel): {
  label: string;
  className: string;
} {
  switch (level) {
    case "high":
      return {
        label: "高置信",
        className: "bg-emerald-500/15 text-emerald-200 ring-1 ring-emerald-400/30",
      };
    case "medium":
      return {
        label: "中置信",
        className: "bg-sky-500/15 text-sky-200 ring-1 ring-sky-400/30",
      };
    case "low":
      return {
        label: "低置信 · 校准中",
        className: "bg-amber-500/15 text-amber-200 ring-1 ring-amber-400/30",
      };
  }
}

export const STANDARD_STAGES: Array<{ kind: StageKind; label: string; short: string }> = [
  { kind: "exploring", label: "代码探索", short: "探索" },
  { kind: "planning", label: "方案规划", short: "规划" },
  { kind: "coding", label: "编写实现", short: "编码" },
  { kind: "verifying", label: "测试验证", short: "验证" },
  { kind: "summarizing", label: "总结交付", short: "总结" },
];

/**
 * Selects a cute context-aware Chinese speech bubble line for Deep-chan.
 */
export function pickMascotDialogue(
  skin: SkinManifest | null | undefined,
  state: MascotState,
  session?: SessionProgressView | null,
  seedIndex = 0,
): string {
  // Context-aware poke responses (DESIGN.md Section 7.3 #5)
  if (state === "poked" && session) {
    if (session.anomaly === "waiting_approval") {
      return "别戳我啦，先去点一下审批确认嘛~";
    }
    if (session.anomaly === "stalled") {
      return "好像卡住半天了，点我旁边按钮切过去看看？";
    }
    if (session.anomaly === "retrying") {
      return "嘘~正在第 " + Math.max(1, session.retry_round) + " 轮修 Bug，替它加油！";
    }
    if (session.stage_progress.stage_kind === "verifying") {
      return "别晃啦，测试快出结果了！";
    }
    if (session.status === "done") {
      return "任务刚搞定，摸摸头收工咯~";
    }
  }

  const lines = skin?.dialogues?.[state];
  if (lines && lines.length > 0) {
    return lines[Math.abs(seedIndex) % lines.length];
  }

  const fallbacks: Record<MascotState, string> = {
    idle_sleep: "深潜待命中…zzZ",
    exploring: "正在代码海洋里捞线索~",
    planning: "理一下思路，准备下潜！",
    coding: "噼里啪啦赶工中！",
    verifying: "跑测试啦，千万全绿！",
    waiting_approval: "主人！这里等你拍板呢~",
    retrying_stalled: "哎呀卡了一下，我再试试！",
    celebrating: "搞定收工，漂漂亮亮！",
    poked: "别戳啦，尾巴要打结了！",
    dragging: "哇~要去哪片海域？",
    edge_peek: "悄悄探头帮你守着进度呢~",
  };
  return fallbacks[state];
}
