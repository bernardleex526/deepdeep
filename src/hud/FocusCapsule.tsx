/**
 * FocusCapsule — Translucent Deep-Ocean Floating HUD Capsule & Edge-Peek Dock
 *
 * Implements DESIGN.md Section 7.2 & 7.3:
 * - Compact ~352px translucent glass pill with Deep-chan perched on the left edge
 * - Top row: Agent badge + host/branch tag + honest ETA + `+N` parallel pill with micro-dots
 * - Bottom row: Stage/step label + dual progress bar (stage primary + turn secondary)
 * - Poke micro-interaction with context-aware Chinese speech bubble + chime
 * - Edge-Peek collapsed tab that expands smoothly on hover or click
 */

import {
  BarChart3,
  ChevronDown,
  ChevronUp,
  GripVertical,
  PanelRightClose,
  Pin,
  Sparkles,
} from "lucide-react";
import { useEffect, useRef, type PointerEvent as ReactPointerEvent } from "react";
import type {
  HudMode,
  MascotState,
  SessionProgressView,
  SkinManifest,
} from "../types/ipc";
import {
  formatHonestEta,
  formatHostBranchTag,
  getAgentChipStyle,
  getSessionPalette,
} from "./format";
import { MascotRenderer } from "./mascot/MascotRenderer";

const EDGE_PEEK_HOVER_COOLDOWN_MS = 400;

export interface FocusCapsuleProps {
  focusSession: SessionProgressView | null;
  sessions: SessionProgressView[];
  mascotState: MascotState;
  skin: SkinManifest | null;
  hudMode: HudMode;
  speechBubble: string | null;
  paused?: boolean;
  embeddedPreview?: boolean;
  onPoke: () => void;
  onToggleQueue: () => void;
  onToggleDetail: () => void;
  onToggleEdgePeek: () => void;
  onOpenDashboard: () => void;
  onStartDemo?: () => void;
  onDragStart?: () => void;
  onDragEnd?: () => void;
}

export function FocusCapsule({
  focusSession,
  sessions,
  mascotState,
  skin,
  hudMode,
  speechBubble,
  paused = false,
  embeddedPreview = false,
  onPoke,
  onToggleQueue,
  onToggleDetail,
  onToggleEdgePeek,
  onOpenDashboard,
  onStartDemo,
  onDragStart,
  onDragEnd,
}: FocusCapsuleProps) {
  const edgePeekEnteredAtRef = useRef<number>(0);

  useEffect(() => {
    if (hudMode === "edge_peek") {
      edgePeekEnteredAtRef.current = Date.now();
    }
  }, [hudMode]);

  const palette = focusSession ? getSessionPalette(focusSession) : null;
  const backgroundSessions = focusSession
    ? sessions.filter((s) => s.session_id !== focusSession.session_id)
    : [];

  const handleGripPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== undefined && e.button !== 0) return;
    onDragStart?.();
  };

  // -------------------------------------------------------------------------
  // Edge-Peek Collapsed Mode (DESIGN.md Section 7.3 #5)
  // -------------------------------------------------------------------------
  if (hudMode === "edge_peek") {
    const dotColor = palette?.dotClass ?? "bg-indigo-400";
    return (
      <button
        type="button"
        onClick={onToggleEdgePeek}
        onMouseEnter={() => {
          if (
            Date.now() - edgePeekEnteredAtRef.current >=
            EDGE_PEEK_HOVER_COOLDOWN_MS
          ) {
            onToggleEdgePeek();
          }
        }}
        aria-label="展开 DeepDeep 悬浮胶囊"
        title="移入或点击展开 DeepDeep 进度条"
        data-testid="hud-edge-peek"
        className="group relative flex items-center gap-1 rounded-l-2xl rounded-r-lg border border-white/15 bg-[#071326]/92 px-2 py-1.5 shadow-[0_10px_28px_-6px_rgba(2,10,24,0.85)] backdrop-blur-xl transition-transform duration-200 hover:-translate-x-1 focus:outline-none focus-visible:ring-2 focus-visible:ring-sky-400"
      >
        <span className="relative flex h-2.5 w-2.5 shrink-0">
          {palette?.pulse && (
            <span
              className={`absolute inline-flex h-full w-full animate-ping rounded-full opacity-75 ${dotColor}`}
            />
          )}
          <span className={`relative inline-flex h-2.5 w-2.5 rounded-full ${dotColor}`} />
        </span>
        <MascotRenderer
          state="edge_peek"
          manifest={skin}
          size={44}
          paused={paused}
        />
        {sessions.length > 1 && (
          <span className="absolute -top-1.5 -left-1.5 rounded-full bg-sky-500 px-1.5 py-0.5 text-[10px] font-semibold leading-none text-slate-950 shadow">
            {sessions.length}
          </span>
        )}
      </button>
    );
  }

  // -------------------------------------------------------------------------
  // Idle Sleeping Capsule (when zero active sessions)
  // -------------------------------------------------------------------------
  if (!focusSession) {
    return (
      <div
        data-testid="hud-idle-capsule"
        className="relative flex w-[348px] items-center gap-2 rounded-2xl border border-white/10 bg-[#071326]/90 px-2.5 py-2 shadow-[0_14px_38px_-10px_rgba(2,12,28,0.85)] backdrop-blur-xl"
      >
        {speechBubble && <SpeechBubble text={speechBubble} />}
        <div
          data-tauri-drag-region=""
          onPointerDown={handleGripPointerDown}
          onPointerUp={() => onDragEnd?.()}
          onPointerCancel={() => onDragEnd?.()}
          title="按住拖动悬浮条"
          className="flex h-10 w-3.5 shrink-0 cursor-grab items-center justify-center rounded text-slate-500 transition hover:text-slate-300 active:cursor-grabbing"
        >
          <GripVertical className="h-3.5 w-3.5 pointer-events-none" />
        </div>
        <button
          type="button"
          onClick={onPoke}
          aria-label="戳一戳鲸鱼娘"
          className="relative -my-2 -ml-1.5 shrink-0 cursor-pointer rounded-full focus:outline-none focus-visible:ring-2 focus-visible:ring-sky-400"
        >
          <MascotRenderer
            state={mascotState}
            manifest={skin}
            size={60}
            paused={paused}
          />
        </button>

        <div className="min-w-0 flex-1">
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-medium text-slate-200">
              深潜待命中…zzZ
            </span>
            <span className="text-[10px] text-slate-400">暂无活跃 Agent</span>
          </div>
          <div className="mt-1.5 flex items-center gap-2">
            {(embeddedPreview || onStartDemo) && onStartDemo && (
              <button
                type="button"
                onClick={onStartDemo}
                className="inline-flex items-center gap-1 rounded-lg bg-sky-500/18 px-2 py-1 text-[11px] font-medium text-sky-200 ring-1 ring-sky-400/30 transition hover:bg-sky-500/28"
              >
                <Sparkles className="h-3 w-3" />
                体验演示模式
              </button>
            )}
            <button
              type="button"
              onClick={onOpenDashboard}
              className="inline-flex items-center gap-1 rounded-lg bg-white/6 px-2 py-1 text-[11px] text-slate-300 transition hover:bg-white/12 hover:text-white"
            >
              <BarChart3 className="h-3 w-3" />
              分析看板
            </button>
          </div>
        </div>

        <button
          type="button"
          onClick={onToggleEdgePeek}
          aria-label="贴边半隐藏"
          title="贴边半隐藏 (Edge Peek)"
          className="rounded-lg p-1 text-slate-400 transition hover:bg-white/8 hover:text-slate-200"
        >
          <PanelRightClose className="h-3.5 w-3.5" />
        </button>
      </div>
    );
  }

  // -------------------------------------------------------------------------
  // Active Focus Capsule
  // -------------------------------------------------------------------------
  const isDone =
    focusSession.status === "done" ||
    focusSession.stage_progress.stage_kind === "done";
  const eta = formatHonestEta(
    focusSession.stage_progress.eta_p50_ms,
    focusSession.stage_progress.eta_low_ms,
    focusSession.stage_progress.eta_high_ms,
    focusSession.confidence,
    focusSession.stage_progress.is_overrun,
    focusSession.stage_progress.overrun_ms,
    isDone,
  );
  const agentChip = getAgentChipStyle(focusSession.agent);
  const hostBranch = formatHostBranchTag(focusSession);
  const stagePct = Math.max(
    0,
    Math.min(100, focusSession.stage_progress.progress_pct),
  );
  const turnPct = Math.max(
    0,
    Math.min(100, focusSession.turn_progress.progress_pct),
  );

  return (
    <div
      data-testid="hud-focus-capsule"
      className={`group relative flex w-[364px] items-center gap-2 rounded-2xl border border-white/12 bg-[#071326]/92 px-2.5 py-2 backdrop-blur-xl transition-shadow duration-300 ${palette?.ringClass ?? ""}`}
    >
      {/* Floating Context-Aware Chinese Speech Bubble */}
      {speechBubble && <SpeechBubble text={speechBubble} />}

      {/* Drag Grip Handle (Tauri native window drag region + mascot drag feedback) */}
      <div
        data-tauri-drag-region=""
        onPointerDown={handleGripPointerDown}
        onPointerUp={() => onDragEnd?.()}
        onPointerCancel={() => onDragEnd?.()}
        title="按住拖动悬浮条"
        className="flex h-10 w-3.5 shrink-0 cursor-grab items-center justify-center rounded text-slate-500 transition hover:text-slate-300 active:cursor-grabbing"
      >
        <GripVertical className="h-3.5 w-3.5 pointer-events-none" />
      </div>

      {/* Left Q-Version Whale-Girl Mascot breaking slightly out of capsule silhouette */}
      <button
        type="button"
        onClick={onPoke}
        aria-label="戳一戳鲸鱼娘"
        title="点我戳一戳~"
        className="relative -my-3 -ml-2 shrink-0 cursor-pointer rounded-full transition-transform duration-150 hover:scale-105 active:scale-95 focus:outline-none focus-visible:ring-2 focus-visible:ring-sky-400"
      >
        <MascotRenderer
          state={mascotState}
          manifest={skin}
          size={66}
          paused={paused}
        />
      </button>

      {/* Main Two-Row Compact Telemetry Area */}
      <div className="min-w-0 flex-1 space-y-1.5">
        {/* Top Row: Agent + Host/Branch + Anomaly/Overrun + Honest ETA + (+N) Queue Pill */}
        <div className="flex items-center justify-between gap-1.5">
          <div className="flex min-w-0 items-center gap-1.5">
            <span
              title={agentChip.label}
              className={`inline-flex shrink-0 items-center rounded px-1.5 py-0.5 font-mono text-[10px] font-semibold tracking-tight ${agentChip.className}`}
            >
              {agentChip.short}
            </span>
            <span
              title={hostBranch}
              className="truncate text-[11px] font-medium text-slate-300"
            >
              {hostBranch}
            </span>
            {focusSession.is_pinned && (
              <Pin
                aria-label="已钉住主槽位"
                className="h-3 w-3 shrink-0 fill-sky-400 text-sky-400"
              />
            )}
          </div>

          <div className="flex shrink-0 items-center gap-1">
            {eta.overrunBadge && (
              <span
                data-testid="hud-overrun-badge"
                className="rounded bg-rose-500/20 px-1.5 py-0.5 text-[10px] font-medium text-rose-200 ring-1 ring-rose-400/35"
              >
                {eta.overrunBadge}
              </span>
            )}
            <span
              data-testid="hud-eta-display"
              title={eta.rangeTooltip}
              className={`rounded-md px-1.5 py-0.5 font-mono text-[11px] font-semibold tabular-nums ${
                focusSession.anomaly === "waiting_approval"
                  ? "bg-amber-500/20 text-amber-200"
                  : focusSession.anomaly === "retrying" ||
                      focusSession.anomaly === "stalled"
                    ? "bg-rose-500/18 text-rose-200"
                    : isDone
                      ? "bg-sky-400/20 text-sky-100"
                      : "bg-white/6 text-sky-100"
              }`}
            >
              {eta.primary}
            </span>

            {backgroundSessions.length > 0 && (
              <button
                type="button"
                onClick={onToggleQueue}
                data-testid="hud-parallel-badge"
                aria-label={`展开 ${sessions.length} 个并行任务队列`}
                title={`点击展开全部 ${sessions.length} 个并行任务`}
                className={`inline-flex items-center gap-1 rounded-full px-1.5 py-0.5 text-[10px] font-semibold transition ${
                  hudMode === "queue"
                    ? "bg-sky-400/25 text-sky-100 ring-1 ring-sky-300/45"
                    : "bg-white/8 text-slate-200 ring-1 ring-white/12 hover:bg-white/14"
                }`}
              >
                <span>+{backgroundSessions.length}</span>
                <span className="flex items-center gap-0.5">
                  {backgroundSessions.slice(0, 3).map((bg) => {
                    const bgPalette = getSessionPalette(bg);
                    return (
                      <span
                        key={bg.session_id}
                        className={`h-1.5 w-1.5 rounded-full ${bgPalette.dotClass}`}
                      />
                    );
                  })}
                </span>
              </button>
            )}
          </div>
        </div>

        {/* Middle Stage Label + Percentage & Quick Detail Toggle */}
        <div className="flex items-center justify-between gap-2">
          <button
            type="button"
            onClick={onToggleDetail}
            title={`${focusSession.stage_progress.label} — 点击查看预测拆解`}
            className="flex min-w-0 flex-1 items-center gap-1.5 text-left transition hover:text-white focus:outline-none"
          >
            {focusSession.anomaly && (
              <span
                className={`shrink-0 rounded px-1 py-0.5 text-[10px] font-semibold leading-none ${palette?.badgeClass ?? ""}`}
              >
                {palette?.statusLabel}
              </span>
            )}
            <span className="truncate text-xs font-medium text-slate-100">
              {focusSession.stage_progress.label}
            </span>
          </button>

          <div className="flex shrink-0 items-center gap-1">
            <span className="font-mono text-[10px] tabular-nums text-slate-400">
              {Math.round(stagePct)}%
            </span>
            <button
              type="button"
              onClick={onToggleDetail}
              aria-label={hudMode === "detail" ? "收起预测拆解" : "展开预测拆解"}
              title={hudMode === "detail" ? "收起预测拆解" : "展开预测拆解"}
              className="rounded p-0.5 text-slate-400 transition hover:bg-white/10 hover:text-sky-200"
            >
              {hudMode === "detail" ? (
                <ChevronUp className="h-3.5 w-3.5" />
              ) : (
                <ChevronDown className="h-3.5 w-3.5" />
              )}
            </button>
            <button
              type="button"
              onClick={onOpenDashboard}
              aria-label="打开历史分析看板"
              title="打开历史分析与设置看板"
              className="rounded p-0.5 text-slate-400 transition hover:bg-white/10 hover:text-sky-200"
            >
              <BarChart3 className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              onClick={onToggleEdgePeek}
              aria-label="贴边半隐藏"
              title="贴边半隐藏 (Edge Peek)"
              className="rounded p-0.5 text-slate-400 transition hover:bg-white/10 hover:text-sky-200"
            >
              <PanelRightClose className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>

        {/* Bottom Dual Progress Bar (Primary Stage Bar + Ultra-Slim Full-Turn Bar) */}
        <div
          className="space-y-1 pt-0.5"
          title={`当前阶段 ${Math.round(stagePct)}% · 本轮总进度 ${Math.round(turnPct)}%`}
        >
          <div className="relative h-1.5 w-full overflow-hidden rounded-full bg-white/10">
            <div
              data-testid="hud-stage-bar"
              className={`relative h-full rounded-full transition-[width] duration-300 ease-out ${palette?.barClass ?? "bg-sky-400"} ${palette?.pulse ? "animate-pulse" : ""}`}
              style={{ width: `${stagePct}%` }}
            >
              {!isDone && !paused && (
                <span className="animate-bar-shimmer pointer-events-none absolute inset-y-0 w-1/3 bg-gradient-to-r from-transparent via-white/35 to-transparent" />
              )}
            </div>
          </div>
          <div className="h-[2.5px] w-full overflow-hidden rounded-full bg-white/6">
            <div
              data-testid="hud-turn-bar"
              className={`h-full rounded-full transition-[width] duration-300 ease-out ${palette?.secondaryBarClass ?? "bg-sky-400/50"}`}
              style={{ width: `${turnPct}%` }}
            />
          </div>
        </div>
      </div>
    </div>
  );
}

function SpeechBubble({ text }: { text: string }) {
  return (
    <div
      role="status"
      data-testid="hud-speech-bubble"
      className="pointer-events-none absolute -top-11 left-3 z-20 max-w-[260px] rounded-xl border border-sky-300/30 bg-[#0a1b36]/95 px-2.5 py-1.5 text-[11px] font-medium leading-snug text-sky-100 shadow-lg backdrop-blur-md"
    >
      <span className="line-clamp-2">{text}</span>
      <span
        aria-hidden="true"
        className="absolute -bottom-1 left-6 h-2 w-2 rotate-45 border-r border-b border-sky-300/30 bg-[#0a1b36]"
      />
    </div>
  );
}

export default FocusCapsule;
