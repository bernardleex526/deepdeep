/**
 * Shared formatting helpers and display metadata for the DeepDeep Dashboard.
 */

import {
  agentKindKey,
  type AgentKind,
  type DemoScenario,
  type EventType,
  type HostApp,
  type SessionStatus,
  type StageKind,
  type TaskArchetype,
} from "../types/ipc";

export interface StageVisualMeta {
  kind: StageKind;
  label: string;
  enLabel: string;
  hex: string;
  barClass: string;
  badgeClass: string;
}

export const STAGE_META: Record<StageKind, StageVisualMeta> = {
  exploring: {
    kind: "exploring",
    label: "代码探索",
    enLabel: "Exploring",
    hex: "#22d3ee",
    barClass: "bg-whale-exploring",
    badgeClass: "bg-cyan-500/15 text-cyan-300 border-cyan-400/30",
  },
  planning: {
    kind: "planning",
    label: "方案规划",
    enLabel: "Planning",
    hex: "#a78bfa",
    barClass: "bg-whale-planning",
    badgeClass: "bg-violet-500/15 text-violet-300 border-violet-400/30",
  },
  coding: {
    kind: "coding",
    label: "代码实现",
    enLabel: "Coding",
    hex: "#38bdf8",
    barClass: "bg-whale-coding",
    badgeClass: "bg-sky-500/15 text-sky-300 border-sky-400/30",
  },
  verifying: {
    kind: "verifying",
    label: "构建验证",
    enLabel: "Verifying",
    hex: "#34d399",
    barClass: "bg-whale-verifying",
    badgeClass: "bg-emerald-500/15 text-emerald-300 border-emerald-400/30",
  },
  summarizing: {
    kind: "summarizing",
    label: "结果总结",
    enLabel: "Summarizing",
    hex: "#7dd3fc",
    barClass: "bg-whale-celebrating",
    badgeClass: "bg-sky-400/15 text-sky-200 border-sky-300/30",
  },
  explicit_step: {
    kind: "explicit_step",
    label: "显式步骤",
    enLabel: "ExplicitStep",
    hex: "#f59e0b",
    barClass: "bg-whale-approval",
    badgeClass: "bg-amber-500/15 text-amber-300 border-amber-400/30",
  },
  idle: {
    kind: "idle",
    label: "待命空闲",
    enLabel: "Idle",
    hex: "#6366f1",
    barClass: "bg-whale-idle",
    badgeClass: "bg-indigo-500/15 text-indigo-300 border-indigo-400/30",
  },
  done: {
    kind: "done",
    label: "已完成",
    enLabel: "Done",
    hex: "#7dd3fc",
    barClass: "bg-whale-celebrating",
    badgeClass: "bg-sky-500/15 text-sky-200 border-sky-400/30",
  },
};

export const STAGE_DISPLAY_ORDER: StageKind[] = [
  "exploring",
  "planning",
  "coding",
  "verifying",
  "summarizing",
  "explicit_step",
];

export const ARCHETYPE_META: Record<
  TaskArchetype,
  { label: string; badgeClass: string }
> = {
  qa: {
    label: "问答调研",
    badgeClass: "bg-cyan-500/15 text-cyan-300 border-cyan-400/30",
  },
  bugfix: {
    label: "缺陷修复",
    badgeClass: "bg-rose-500/15 text-rose-300 border-rose-400/30",
  },
  feature: {
    label: "功能开发",
    badgeClass: "bg-sky-500/15 text-sky-300 border-sky-400/30",
  },
  refactor: {
    label: "架构重构",
    badgeClass: "bg-violet-500/15 text-violet-300 border-violet-400/30",
  },
  unknown: {
    label: "通用任务",
    badgeClass: "bg-slate-500/15 text-slate-300 border-slate-400/30",
  },
};

export const STATUS_META: Record<
  SessionStatus,
  { label: string; dotClass: string; badgeClass: string }
> = {
  running: {
    label: "执行中",
    dotClass: "bg-whale-coding",
    badgeClass: "bg-sky-500/15 text-sky-300 border-sky-400/30",
  },
  waiting: {
    label: "待审批",
    dotClass: "bg-whale-approval",
    badgeClass: "bg-amber-500/15 text-amber-300 border-amber-400/30",
  },
  stalled: {
    label: "疑似卡住",
    dotClass: "bg-whale-alert",
    badgeClass: "bg-rose-500/15 text-rose-300 border-rose-400/30",
  },
  done: {
    label: "已完成",
    dotClass: "bg-whale-verifying",
    badgeClass: "bg-emerald-500/15 text-emerald-300 border-emerald-400/30",
  },
  archived: {
    label: "已归档",
    dotClass: "bg-slate-400",
    badgeClass: "bg-slate-500/15 text-slate-300 border-slate-400/25",
  },
};

export const EVENT_TYPE_META: Record<
  EventType,
  { label: string; badgeClass: string }
> = {
  session_start: {
    label: "会话开始",
    badgeClass: "bg-indigo-500/15 text-indigo-300 border-indigo-400/30",
  },
  prompt_submit: {
    label: "提交指令",
    badgeClass: "bg-sky-500/15 text-sky-300 border-sky-400/30",
  },
  plan_update: {
    label: "计划更新",
    badgeClass: "bg-violet-500/15 text-violet-300 border-violet-400/30",
  },
  tool_start: {
    label: "工具启动",
    badgeClass: "bg-cyan-500/15 text-cyan-300 border-cyan-400/30",
  },
  tool_end: {
    label: "工具完成",
    badgeClass: "bg-emerald-500/15 text-emerald-300 border-emerald-400/30",
  },
  tool_fail: {
    label: "工具报错",
    badgeClass: "bg-rose-500/15 text-rose-300 border-rose-400/30",
  },
  permission_request: {
    label: "审批请求",
    badgeClass: "bg-amber-500/15 text-amber-300 border-amber-400/30",
  },
  notification: {
    label: "系统通知",
    badgeClass: "bg-amber-500/15 text-amber-200 border-amber-400/25",
  },
  assistant_text: {
    label: "助手输出",
    badgeClass: "bg-slate-500/15 text-slate-300 border-slate-400/25",
  },
  turn_stop: {
    label: "轮次结束",
    badgeClass: "bg-sky-400/15 text-sky-200 border-sky-300/30",
  },
  subagent_stop: {
    label: "子代理结束",
    badgeClass: "bg-teal-500/15 text-teal-300 border-teal-400/30",
  },
  session_end: {
    label: "会话结束",
    badgeClass: "bg-slate-500/15 text-slate-300 border-slate-400/25",
  },
};

export interface DemoScenarioOption {
  id: DemoScenario;
  title: string;
  shortTitle: string;
  description: string;
  accentClass: string;
}

export const DEMO_SCENARIOS: DemoScenarioOption[] = [
  {
    id: "single_smooth",
    title: "单任务顺畅流",
    shortTitle: "单任务顺畅流",
    description: "显式 5 步计划完整走完探索、规划、编码、验证到撒花收工",
    accentClass: "text-whale-coding",
  },
  {
    id: "orca_parallel",
    title: "Orca 多分支并行",
    shortTitle: "Orca 多分支并行",
    description: "同一仓库 4 个 worktree 任务并行推进，演示智能焦点与 +N 队列",
    accentClass: "text-whale-exploring",
  },
  {
    id: "approval_preempt",
    title: "审批抢占",
    shortTitle: "审批抢占",
    description: "后台任务触发权限审批立即抢占主槽位，点击唤起窗口自动恢复",
    accentClass: "text-whale-approval",
  },
  {
    id: "retry_overrun",
    title: "重试超时重校准",
    shortTitle: "重试超时重校准",
    description: "pytest 连续失败进入第 2 轮重试，超时动态重估永不卡死 99%",
    accentClass: "text-whale-alert",
  },
  {
    id: "stalled_recovery",
    title: "卡死恢复",
    shortTitle: "卡死恢复",
    description: "静默超过动态阈值触发 Stalled 预警，收到新事件后平滑恢复",
    accentClass: "text-whale-planning",
  },
];

export function getAgentBadgeStyle(agent: AgentKind): {
  short: string;
  badgeClass: string;
} {
  const key = agentKindKey(agent);
  switch (key) {
    case "claude_code":
      return {
        short: "CC",
        badgeClass: "bg-orange-500/15 text-orange-300 border-orange-400/30",
      };
    case "codex":
      return {
        short: "CX",
        badgeClass: "bg-emerald-500/15 text-emerald-300 border-emerald-400/30",
      };
    case "antigravity":
      return {
        short: "AG",
        badgeClass: "bg-sky-500/15 text-sky-300 border-sky-400/30",
      };
    case "gemini_cli":
      return {
        short: "GM",
        badgeClass: "bg-violet-500/15 text-violet-300 border-violet-400/30",
      };
    case "open_code":
      return {
        short: "OC",
        badgeClass: "bg-cyan-500/15 text-cyan-300 border-cyan-400/30",
      };
    default:
      return {
        short: key.slice(0, 2).toUpperCase() || "AI",
        badgeClass: "bg-slate-500/15 text-slate-300 border-slate-400/30",
      };
  }
}

export function getHostBadgeClass(host: HostApp): string {
  switch (host) {
    case "orca":
      return "bg-cyan-500/15 text-cyan-200 border-cyan-400/30";
    case "codex_desktop":
      return "bg-emerald-500/15 text-emerald-200 border-emerald-400/30";
    case "antigravity_app":
    case "antigravity_ide":
      return "bg-indigo-500/15 text-indigo-200 border-indigo-400/30";
    case "terminal":
      return "bg-slate-600/20 text-slate-200 border-slate-500/30";
    default:
      return "bg-slate-700/25 text-slate-300 border-slate-600/30";
  }
}

export function formatDuration(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return "—";
  const clamped = Math.max(0, ms);
  if (clamped < 1000) return `${Math.round(clamped)}ms`;
  const totalSec = Math.round(clamped / 1000);
  if (totalSec < 60) return `${totalSec}s`;
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  if (mins < 60) {
    return secs === 0 ? `${mins}m` : `${mins}m ${secs}s`;
  }
  const hours = Math.floor(mins / 60);
  const remMins = mins % 60;
  return remMins === 0 ? `${hours}h` : `${hours}h ${remMins}m`;
}

export function formatSeconds(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return "—";
  const sec = ms / 1000;
  return `${sec >= 100 ? Math.round(sec) : sec.toFixed(1)}s`;
}

export function formatSignedDeltaSec(deltaMs: number): string {
  const sec = deltaMs / 1000;
  const sign = sec > 0 ? "+" : sec < 0 ? "-" : "";
  return `${sign}${Math.abs(sec).toFixed(1)}s`;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(1)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb.toFixed(1)} MB`;
  return `${(mb / 1024).toFixed(2)} GB`;
}

export function formatRepoShort(repoId: string | null | undefined): string {
  if (!repoId) return "未识别仓库";
  const cleaned = repoId.replace(/^https?:\/\//, "").replace(/^github\.com\//, "");
  return cleaned || repoId;
}

export function formatTimestamp(ms: number | null | undefined): string {
  if (!ms || !Number.isFinite(ms)) return "—";
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

export function formatShortTime(ms: number | null | undefined): string {
  if (!ms || !Number.isFinite(ms)) return "—";
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function formatOffsetFrom(baseMs: number, tsMs: number): string {
  const diffSec = Math.max(0, Math.round((tsMs - baseMs) / 1000));
  const mins = Math.floor(diffSec / 60);
  const secs = diffSec % 60;
  return `+${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
}
