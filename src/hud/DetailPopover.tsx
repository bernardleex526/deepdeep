/**
 * DetailPopover — Prediction Breakdown, Step Checklist & P50/P80 Gauge
 *
 * Implements DESIGN.md Section 7.3 #2:
 * - Explicit plan step checklist (done/in-progress/pending/failed/added) OR
 *   5-stage implicit development pipeline timeline
 * - Elapsed vs Historical P50 / P80 comparison bar with clear tick markers
 * - Confidence tier, L1–L5 bucket level, effective sample count, pace factor,
 *   active command, Chinese `reason_text`, and optional LLM diagnostic card
 * - Top-3 similar historical sessions linking straight into Dashboard History
 */

import {
  AlertCircle,
  BarChart3,
  CheckCircle2,
  Circle,
  Clock,
  ExternalLink,
  History,
  Layers,
  ListChecks,
  MinusCircle,
  Sparkles,
  Terminal,
  X,
} from "lucide-react";
import type { FocusResult, SessionProgressView, StageKind } from "../types/ipc";
import {
  STANDARD_STAGES,
  formatBucketLabel,
  formatConfidenceMeta,
  formatDurationShort,
  formatHonestEta,
  formatHostBranchTag,
  formatRelativeTime,
  getAgentChipStyle,
  getSessionPalette,
} from "./format";

export interface DetailPopoverProps {
  session: SessionProgressView;
  sessionCount: number;
  focusFeedback: FocusResult | null;
  onFocusWindow: (sessionId: string) => void;
  onSwitchToQueue: () => void;
  onOpenDashboard: (tab?: "analytics" | "history" | "settings", sessionId?: string) => void;
  onClose: () => void;
}

const STAGE_ORDER: StageKind[] = [
  "exploring",
  "planning",
  "coding",
  "verifying",
  "summarizing",
];

function stageRank(kind: StageKind): number {
  if (kind === "done") return STAGE_ORDER.length;
  if (kind === "explicit_step") return 2;
  const idx = STAGE_ORDER.indexOf(kind);
  return idx === -1 ? 0 : idx;
}

export function DetailPopover({
  session,
  sessionCount,
  focusFeedback,
  onFocusWindow,
  onSwitchToQueue,
  onOpenDashboard,
  onClose,
}: DetailPopoverProps) {
  const palette = getSessionPalette(session);
  const agentChip = getAgentChipStyle(session.agent);
  const confidenceMeta = formatConfidenceMeta(session.confidence);
  const isDone =
    session.status === "done" || session.stage_progress.stage_kind === "done";

  const stageEta = formatHonestEta(
    session.stage_progress.eta_p50_ms,
    session.stage_progress.eta_low_ms,
    session.stage_progress.eta_high_ms,
    session.confidence,
    session.stage_progress.is_overrun,
    session.stage_progress.overrun_ms,
    isDone,
  );
  const turnEta = formatHonestEta(
    session.turn_progress.eta_p50_ms,
    session.turn_progress.eta_low_ms,
    session.turn_progress.eta_high_ms,
    session.confidence,
    session.stage_progress.is_overrun,
    0,
    isDone,
  );

  // Compute Elapsed vs Historical P50 / P80 Gauge coordinates
  const elapsedMs = session.stage_progress.elapsed_ms;
  const p50Ms = session.stage_progress.baseline_p50_ms ?? null;
  const p80Ms = session.stage_progress.baseline_p80_ms ?? null;
  const gaugeMaxMs = Math.max(
    elapsedMs,
    p80Ms ?? 0,
    p50Ms ?? 0,
    elapsedMs + session.stage_progress.eta_p80_ms,
    15_000,
  ) * 1.08;

  const elapsedPct = Math.min(100, (elapsedMs / gaugeMaxMs) * 100);
  const p50MarkerPct = p50Ms ? Math.min(96, (p50Ms / gaugeMaxMs) * 100) : null;
  const p80MarkerPct = p80Ms ? Math.min(98, (p80Ms / gaugeMaxMs) * 100) : null;

  const currentRank = stageRank(session.stage_progress.stage_kind);
  const similarTop3 = session.similar_sessions.slice(0, 3);

  return (
    <section
      aria-label="预测拆解详情"
      data-testid="hud-detail-popover"
      className="mt-2 w-[364px] overflow-hidden rounded-2xl border border-white/12 bg-[#071326]/95 shadow-[0_18px_46px_-12px_rgba(2,10,24,0.92)] backdrop-blur-xl"
    >
      {/* Header Bar */}
      <header className="flex items-center justify-between border-b border-white/8 px-3 py-2">
        <div className="flex items-center gap-1.5">
          {sessionCount > 1 && (
            <button
              type="button"
              onClick={onSwitchToQueue}
              className="inline-flex items-center gap-1 rounded-md px-2 py-0.5 text-[11px] font-medium text-slate-400 transition hover:bg-white/6 hover:text-slate-200"
            >
              <Layers className="h-3 w-3" />
              并行队列 ({sessionCount})
            </button>
          )}
          <span className="inline-flex items-center gap-1 rounded-md bg-sky-400/18 px-2 py-0.5 text-[11px] font-semibold text-sky-100">
            <ListChecks className="h-3 w-3" />
            预测拆解
          </span>
        </div>

        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => onFocusWindow(session.session_id)}
            title="一键唤起目标窗口"
            className="inline-flex items-center gap-1 rounded-md bg-sky-500/15 px-2 py-0.5 text-[11px] font-medium text-sky-200 ring-1 ring-sky-400/30 transition hover:bg-sky-500/25"
          >
            <ExternalLink className="h-3 w-3" />
            切窗
          </button>
          <button
            type="button"
            onClick={onClose}
            aria-label="收起预测拆解"
            className="rounded-md p-1 text-slate-400 transition hover:bg-white/8 hover:text-slate-200"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </header>

      {focusFeedback && (
        <div
          role="status"
          className={`border-b border-white/8 px-3 py-1.5 text-[11px] ${
            focusFeedback.needs_permission
              ? "bg-amber-500/12 text-amber-200"
              : "bg-sky-500/12 text-sky-200"
          }`}
        >
          <p>{focusFeedback.message}</p>
          {focusFeedback.permission_hint && (
            <p className="mt-0.5 text-[10px] opacity-85">
              {focusFeedback.permission_hint}
            </p>
          )}
        </div>
      )}

      <div className="deepdeep-scroll max-h-[420px] space-y-3 overflow-y-auto p-3">
        {/* Session Identity & Title */}
        <div>
          <div className="flex flex-wrap items-center gap-1.5 text-[10px]">
            <span className={`rounded px-1.5 py-0.5 font-mono font-semibold ${agentChip.className}`}>
              {agentChip.label}
            </span>
            <span className="rounded bg-white/6 px-1.5 py-0.5 text-slate-300">
              {formatHostBranchTag(session)}
            </span>
            {session.model && (
              <span className="rounded bg-white/5 px-1.5 py-0.5 font-mono text-slate-400">
                {session.model}
              </span>
            )}
          </div>
          <h3 className="mt-1.5 text-xs font-semibold leading-snug text-slate-100">
            {session.title}
          </h3>
        </div>

        {/* Dual ETA Readout Strip (Current Stage vs Whole Turn) */}
        <div className="grid grid-cols-2 gap-2">
          <div className="rounded-xl border border-white/8 bg-white/[0.03] px-2.5 py-2">
            <span className="text-[10px] text-slate-400">当前阶段剩余</span>
            <p className="mt-0.5 font-mono text-xs font-semibold text-sky-100">
              {stageEta.primary}
            </p>
            <p className="mt-0.5 text-[10px] text-slate-400">
              已耗时 {formatDurationShort(session.stage_progress.elapsed_ms)}
            </p>
          </div>
          <div className="rounded-xl border border-white/8 bg-white/[0.03] px-2.5 py-2">
            <span className="text-[10px] text-slate-400">本轮总 ETA</span>
            <p className="mt-0.5 font-mono text-xs font-semibold text-slate-100">
              {turnEta.primary}
            </p>
            <p className="mt-0.5 text-[10px] text-slate-400">
              进度 {session.turn_progress.completed_units}/
              {session.turn_progress.estimated_total_units} · 已用{" "}
              {formatDurationShort(session.turn_progress.elapsed_ms)}
            </p>
          </div>
        </div>

        {/* Elapsed vs Historical P50 / P80 Visual Comparison Bar */}
        <div
          data-testid="detail-baseline-gauge"
          className="rounded-xl border border-white/8 bg-white/[0.025] p-2.5"
        >
          <div className="flex items-center justify-between text-[10px]">
            <span className="inline-flex items-center gap-1 font-medium text-slate-300">
              <Clock className="h-3 w-3 text-sky-300" />
              当前耗时 vs 历史基线
            </span>
            <span className="font-mono text-slate-400">
              已用 {formatDurationShort(elapsedMs)}
              {p50Ms ? ` · P50 ${formatDurationShort(p50Ms)}` : ""}
              {p80Ms ? ` · P80 ${formatDurationShort(p80Ms)}` : ""}
            </span>
          </div>

          <div className="relative mt-3 mb-4 h-2.5 w-full rounded-full bg-white/8">
            <div
              className={`h-full rounded-full transition-[width] duration-300 ${
                session.stage_progress.is_overrun
                  ? "bg-gradient-to-r from-amber-400 via-orange-400 to-rose-400"
                  : palette.barClass
              }`}
              style={{ width: `${elapsedPct}%` }}
            />

            {p50MarkerPct !== null && (
              <div
                data-testid="marker-p50"
                style={{ left: `${p50MarkerPct}%` }}
                className="pointer-events-none absolute -top-1 bottom-0 flex -translate-x-1/2 flex-col items-center"
              >
                <span className="h-4 w-[2px] rounded-full bg-sky-300 shadow-[0_0_6px_rgba(125,211,252,0.8)]" />
                <span className="mt-0.5 whitespace-nowrap font-mono text-[9px] font-medium text-sky-300">
                  P50 {formatDurationShort(p50Ms!)}
                </span>
              </div>
            )}

            {p80MarkerPct !== null && (
              <div
                data-testid="marker-p80"
                style={{ left: `${p80MarkerPct}%` }}
                className="pointer-events-none absolute -top-1 bottom-0 flex -translate-x-1/2 flex-col items-center"
              >
                <span className="h-4 w-[2px] rounded-full bg-amber-300 shadow-[0_0_6px_rgba(252,211,77,0.75)]" />
                <span className="mt-0.5 whitespace-nowrap font-mono text-[9px] font-medium text-amber-300">
                  P80 {formatDurationShort(p80Ms!)}
                </span>
              </div>
            )}
          </div>
        </div>

        {/* Explicit Plan Checklist OR 5-Stage Implicit Timeline */}
        {session.plan_items.length > 0 ? (
          <div data-testid="detail-plan-checklist" className="space-y-1.5">
            <div className="flex items-center justify-between text-[10px]">
              <span className="font-medium text-slate-300">显式计划步骤</span>
              <span className="font-mono text-slate-400">
                {session.plan_items.filter((i) => i.status === "completed").length}/
                {session.plan_items.length} 完成
              </span>
            </div>
            <ul className="space-y-1">
              {session.plan_items.map((item) => {
                const isActive = item.status === "in_progress";
                return (
                  <li
                    key={item.id}
                    className={`flex items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-[11px] ${
                      isActive
                        ? "bg-sky-500/12 text-sky-100 ring-1 ring-sky-400/25"
                        : "bg-white/[0.02] text-slate-300"
                    }`}
                  >
                    <div className="flex min-w-0 items-center gap-1.5">
                      {item.status === "completed" ? (
                        <CheckCircle2 className="h-3.5 w-3.5 shrink-0 text-emerald-400" />
                      ) : item.status === "in_progress" ? (
                        <span className="relative flex h-3.5 w-3.5 shrink-0 items-center justify-center">
                          <span className="absolute h-2.5 w-2.5 animate-ping rounded-full bg-sky-400/50" />
                          <span className="h-2 w-2 rounded-full bg-sky-300" />
                        </span>
                      ) : item.status === "failed" ? (
                        <AlertCircle className="h-3.5 w-3.5 shrink-0 text-rose-400" />
                      ) : item.status === "skipped" ? (
                        <MinusCircle className="h-3.5 w-3.5 shrink-0 text-slate-500" />
                      ) : (
                        <Circle className="h-3.5 w-3.5 shrink-0 text-slate-500" />
                      )}
                      <span
                        className={`truncate ${
                          item.status === "completed"
                            ? "text-slate-400 line-through decoration-slate-600"
                            : ""
                        }`}
                      >
                        {item.label}
                      </span>
                      {item.is_added_dynamically && (
                        <span className="shrink-0 rounded bg-amber-500/18 px-1 py-0.5 text-[9px] font-medium text-amber-200">
                          新增
                        </span>
                      )}
                    </div>

                    <span className="shrink-0 font-mono text-[10px] tabular-nums text-slate-400">
                      {item.elapsed_ms != null
                        ? formatDurationShort(item.elapsed_ms)
                        : item.estimated_ms != null
                          ? `~${formatDurationShort(item.estimated_ms)}`
                          : "—"}
                    </span>
                  </li>
                );
              })}
            </ul>
          </div>
        ) : (
          <div data-testid="detail-stage-timeline" className="space-y-1.5">
            <span className="text-[10px] font-medium text-slate-300">
              隐式开发阶段时间轴
            </span>
            <div className="grid grid-cols-5 gap-1">
              {STANDARD_STAGES.map((st, idx) => {
                const done = idx < currentRank || isDone;
                const active = !isDone && idx === currentRank;
                return (
                  <div
                    key={st.kind}
                    className={`flex flex-col items-center rounded-lg px-1 py-1.5 text-center ${
                      active
                        ? "bg-sky-500/20 text-sky-100 ring-1 ring-sky-400/40"
                        : done
                          ? "bg-emerald-500/12 text-emerald-200"
                          : "bg-white/[0.03] text-slate-500"
                    }`}
                  >
                    <span className="text-[10px] font-semibold">{st.short}</span>
                  </div>
                );
              })}
            </div>
          </div>
        )}

        {/* Explainable Prediction Basis Card */}
        <div
          data-testid="detail-reason-card"
          className="space-y-2 rounded-xl border border-white/8 bg-white/[0.03] p-2.5"
        >
          <div className="flex flex-wrap items-center gap-1.5 text-[10px]">
            <span className={`rounded px-1.5 py-0.5 font-medium ${confidenceMeta.className}`}>
              {confidenceMeta.label}
            </span>
            <span className="rounded bg-white/8 px-1.5 py-0.5 text-slate-200">
              {formatBucketLabel(session.bucket_level)}
            </span>
            <span className="rounded bg-white/6 px-1.5 py-0.5 font-mono text-slate-300">
              n={session.sample_count}
            </span>
            {session.turn_progress.pace_factor != null && (
              <span className="rounded bg-cyan-500/15 px-1.5 py-0.5 font-mono text-cyan-200">
                速率 {session.turn_progress.pace_factor.toFixed(2)}×
              </span>
            )}
            {session.active_command && (
              <span className="inline-flex items-center gap-1 rounded bg-white/8 px-1.5 py-0.5 font-mono text-emerald-200">
                <Terminal className="h-2.5 w-2.5" />
                {session.active_command}
              </span>
            )}
          </div>

          <p className="text-[11px] leading-relaxed text-slate-200">
            {session.reason_text}
          </p>

          {session.llm_diagnostic && (
            <div className="flex items-start gap-1.5 rounded-lg bg-amber-500/10 px-2 py-1.5 text-[10.5px] leading-relaxed text-amber-100 ring-1 ring-amber-400/25">
              <Sparkles className="mt-0.5 h-3 w-3 shrink-0 text-amber-300" />
              <span>{session.llm_diagnostic}</span>
            </div>
          )}
        </div>

        {/* Top-3 Comparable Historical Sessions */}
        {similarTop3.length > 0 && (
          <div data-testid="detail-similar-sessions" className="space-y-1.5">
            <div className="flex items-center justify-between text-[10px]">
              <span className="inline-flex items-center gap-1 font-medium text-slate-300">
                <History className="h-3 w-3 text-sky-300" />
                同类历史任务参考
              </span>
              <button
                type="button"
                onClick={() => onOpenDashboard("analytics")}
                className="inline-flex items-center gap-0.5 text-sky-300 transition hover:text-sky-200"
              >
                <BarChart3 className="h-3 w-3" />
                完整分析
              </button>
            </div>
            <ul className="space-y-1">
              {similarTop3.map((ref) => (
                <li key={ref.session_id}>
                  <button
                    type="button"
                    onClick={() => onOpenDashboard("history", ref.session_id)}
                    className="flex w-full items-center justify-between gap-2 rounded-lg bg-white/[0.025] px-2 py-1.5 text-left text-[11px] text-slate-300 transition hover:bg-sky-500/12 hover:text-white"
                  >
                    <span className="truncate">{ref.title}</span>
                    <span className="shrink-0 font-mono text-[10px] text-slate-400">
                      {formatDurationShort(ref.duration_ms)} ·{" "}
                      {formatRelativeTime(ref.ended_at_ms)}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          </div>
        )}
      </div>
    </section>
  );
}

export default DetailPopover;
