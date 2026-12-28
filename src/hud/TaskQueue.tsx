/**
 * TaskQueue — Multi-Agent Parallel Expandable Queue (DESIGN.md Section 7.2)
 *
 * Lists all active sessions sorted by focus priority, supporting Pin,
 * one-click Focus Window, Dismiss, and drill-down into DetailPopover.
 */

import {
  ExternalLink,
  Layers,
  ListChecks,
  Pin,
  PinOff,
  X,
} from "lucide-react";
import type { FocusResult, SessionProgressView } from "../types/ipc";
import {
  formatHonestEta,
  formatHostBranchTag,
  getAgentChipStyle,
  getSessionPalette,
} from "./format";

export interface TaskQueueProps {
  sessions: SessionProgressView[];
  focusSessionId: string | null;
  selectedSessionId: string | null;
  focusFeedback: FocusResult | null;
  onSelectSession: (sessionId: string) => void;
  onPinSession: (sessionId: string | null) => void;
  onFocusWindow: (sessionId: string) => void;
  onDismissSession: (sessionId: string) => void;
  onSwitchToDetail: () => void;
  onClose: () => void;
}

export function TaskQueue({
  sessions,
  focusSessionId,
  selectedSessionId,
  focusFeedback,
  onSelectSession,
  onPinSession,
  onFocusWindow,
  onDismissSession,
  onSwitchToDetail,
  onClose,
}: TaskQueueProps) {
  return (
    <section
      aria-label="并行任务队列"
      data-testid="hud-task-queue"
      className="mt-2 w-[364px] overflow-hidden rounded-2xl border border-white/12 bg-[#071326]/94 shadow-[0_18px_44px_-12px_rgba(2,10,24,0.9)] backdrop-blur-xl"
    >
      {/* Header Bar with Queue / Detail Tab Switcher */}
      <header className="flex items-center justify-between border-b border-white/8 px-3 py-2">
        <div className="flex items-center gap-1.5">
          <span className="inline-flex items-center gap-1 rounded-md bg-sky-400/18 px-2 py-0.5 text-[11px] font-semibold text-sky-100">
            <Layers className="h-3 w-3" />
            并行队列 ({sessions.length})
          </span>
          <button
            type="button"
            onClick={onSwitchToDetail}
            className="inline-flex items-center gap-1 rounded-md px-2 py-0.5 text-[11px] font-medium text-slate-400 transition hover:bg-white/6 hover:text-slate-200"
          >
            <ListChecks className="h-3 w-3" />
            预测拆解
          </button>
        </div>

        <button
          type="button"
          onClick={onClose}
          aria-label="收起任务队列"
          className="rounded-md p-1 text-slate-400 transition hover:bg-white/8 hover:text-slate-200"
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </header>

      {/* Inline Window Focus Feedback / Permission Hint */}
      {focusFeedback && (
        <div
          role="status"
          data-testid="queue-focus-feedback"
          className={`border-b border-white/8 px-3 py-1.5 text-[11px] ${
            focusFeedback.needs_permission
              ? "bg-amber-500/12 text-amber-200"
              : focusFeedback.focused
                ? "bg-sky-500/12 text-sky-200"
                : "bg-rose-500/12 text-rose-200"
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

      {/* Session List */}
      <ul className="deepdeep-scroll max-h-72 divide-y divide-white/6 overflow-y-auto">
        {sessions.length === 0 ? (
          <li className="px-4 py-6 text-center text-xs text-slate-400">
            当前没有活跃的 Agent 任务
          </li>
        ) : (
          sessions.map((session) => {
            const palette = getSessionPalette(session);
            const agentChip = getAgentChipStyle(session.agent);
            const isFocus = session.session_id === focusSessionId;
            const isSelected = session.session_id === selectedSessionId;
            const isDone =
              session.status === "done" ||
              session.stage_progress.stage_kind === "done";
            const eta = formatHonestEta(
              session.stage_progress.eta_p50_ms,
              session.stage_progress.eta_low_ms,
              session.stage_progress.eta_high_ms,
              session.confidence,
              session.stage_progress.is_overrun,
              session.stage_progress.overrun_ms,
              isDone,
            );
            const stagePct = Math.max(
              0,
              Math.min(100, session.stage_progress.progress_pct),
            );
            const turnPct = Math.max(
              0,
              Math.min(100, session.turn_progress.progress_pct),
            );

            return (
              <li
                key={session.session_id}
                data-testid={`queue-item-${session.session_id}`}
                className={`relative px-3 py-2.5 transition ${
                  isSelected
                    ? "bg-sky-500/10"
                    : "hover:bg-white/[0.04]"
                }`}
              >
                {/* Focus slot highlight rail */}
                {isFocus && (
                  <span
                    aria-hidden="true"
                    className={`absolute inset-y-2 left-0.5 w-[3px] rounded-full ${palette.dotClass}`}
                  />
                )}

                <div className="flex items-start justify-between gap-2">
                  {/* Clickable main body drills into DetailPopover */}
                  <button
                    type="button"
                    onClick={() => onSelectSession(session.session_id)}
                    className="min-w-0 flex-1 text-left focus:outline-none"
                  >
                    <div className="flex items-center gap-1.5">
                      <span
                        title={agentChip.label}
                        className={`inline-flex shrink-0 items-center rounded px-1.5 py-0.5 font-mono text-[10px] font-semibold ${agentChip.className}`}
                      >
                        {agentChip.short}
                      </span>
                      <span className="truncate text-[11px] font-medium text-slate-200">
                        {formatHostBranchTag(session)}
                      </span>
                      {session.subagent_count > 0 && (
                        <span className="shrink-0 rounded bg-white/8 px-1 py-0.5 text-[9px] text-slate-300">
                          +{session.subagent_count} 子任务
                        </span>
                      )}
                      {session.anomaly && (
                        <span
                          className={`shrink-0 rounded px-1 py-0.5 text-[9px] font-semibold ${palette.badgeClass}`}
                        >
                          {palette.statusLabel}
                        </span>
                      )}
                    </div>

                    <p className="mt-1 truncate text-xs font-medium text-slate-100">
                      {session.stage_progress.label}
                    </p>

                    <div className="mt-1.5 flex items-center gap-2">
                      <div className="flex-1 space-y-0.5">
                        <div className="h-1 w-full overflow-hidden rounded-full bg-white/10">
                          <div
                            className={`h-full rounded-full ${palette.barClass}`}
                            style={{ width: `${stagePct}%` }}
                          />
                        </div>
                        <div className="h-[2px] w-full overflow-hidden rounded-full bg-white/6">
                          <div
                            className={`h-full rounded-full ${palette.secondaryBarClass}`}
                            style={{ width: `${turnPct}%` }}
                          />
                        </div>
                      </div>
                      <span
                        title={eta.rangeTooltip}
                        className="shrink-0 font-mono text-[10px] tabular-nums text-sky-200/90"
                      >
                        {eta.primary}
                      </span>
                    </div>
                  </button>

                  {/* Row Action Controls: Pin / Focus Window / Dismiss */}
                  <div className="flex shrink-0 items-center gap-0.5 pt-0.5">
                    <button
                      type="button"
                      onClick={() =>
                        onPinSession(
                          session.is_pinned ? null : session.session_id,
                        )
                      }
                      aria-label={
                        session.is_pinned
                          ? `取消钉住 ${session.branch ?? session.session_id}`
                          : `钉住 ${session.branch ?? session.session_id}`
                      }
                      title={session.is_pinned ? "取消钉住主槽位" : "钉住到主槽位"}
                      className={`rounded-md p-1 transition ${
                        session.is_pinned
                          ? "bg-sky-500/20 text-sky-300"
                          : "text-slate-400 hover:bg-white/10 hover:text-slate-100"
                      }`}
                    >
                      {session.is_pinned ? (
                        <PinOff className="h-3.5 w-3.5" />
                      ) : (
                        <Pin className="h-3.5 w-3.5" />
                      )}
                    </button>

                    <button
                      type="button"
                      onClick={() => onFocusWindow(session.session_id)}
                      aria-label={`唤起 ${session.branch ?? session.session_id} 窗口`}
                      title="一键唤起对应终端 / ADE 窗口"
                      className="rounded-md p-1 text-slate-400 transition hover:bg-sky-500/20 hover:text-sky-200"
                    >
                      <ExternalLink className="h-3.5 w-3.5" />
                    </button>

                    <button
                      type="button"
                      onClick={() => onDismissSession(session.session_id)}
                      aria-label={`隐藏 ${session.branch ?? session.session_id}`}
                      title="暂时从悬浮视图隐藏（后台仍继续记录）"
                      className="rounded-md p-1 text-slate-500 transition hover:bg-rose-500/18 hover:text-rose-200"
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              </li>
            );
          })
        )}
      </ul>
    </section>
  );
}

export default TaskQueue;
