import {
  ChartNoAxesColumn,
  ChevronDown,
  GripVertical,
  PanelRightClose,
  Pin,
} from "lucide-react";
import { useEffect, useRef } from "react";
import {
  formatAgentLabel,
  type HudMode,
  type MascotState,
  type SessionProgressView,
  type SkinManifest,
} from "../types/ipc";
import { formatHonestEta, getSessionPalette } from "./format";
import { MascotRenderer } from "./mascot/MascotRenderer";

export interface FocusCapsuleProps {
  focusSession: SessionProgressView | null;
  sessions: SessionProgressView[];
  mascotState: MascotState;
  skin: SkinManifest | null;
  hudMode: HudMode;
  speechBubble: string | null;
  paused?: boolean;
  allowPeek?: boolean;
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
  allowPeek = true,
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
    if (hudMode === "edge_peek") edgePeekEnteredAtRef.current = Date.now();
  }, [hudMode]);

  const task = focusSession;
  const stage = task?.stage_progress;
  const eta =
    task &&
    stage &&
    formatHonestEta(
      stage.eta_p50_ms,
      stage.eta_low_ms,
      stage.eta_high_ms,
      task.confidence,
      stage.is_overrun,
      stage.overrun_ms,
      task.status === "done",
    );

  if (hudMode === "edge_peek") {
    return (
      <button
        className="peek"
        data-testid="hud-edge-peek"
        aria-label="展开 DeepDeep 悬浮胶囊"
        onClick={onToggleEdgePeek}
        onMouseEnter={() => {
          if (Date.now() - edgePeekEnteredAtRef.current >= 400)
            onToggleEdgePeek();
        }}
      >
        <MascotRenderer
          state="edge_peek"
          manifest={skin}
          size={56}
          paused={paused}
        />
        {sessions.length > 1 && <span>{sessions.length}</span>}
      </button>
    );
  }

  return (
    <div
      className="capsule"
      data-testid={task ? "hud-focus-capsule" : "hud-idle-capsule"}
    >
      <div
        data-tauri-drag-region=""
        className="grip"
        title="按住拖动悬浮窗"
        onPointerDown={(e) => {
          if (!e.button) onDragStart?.();
        }}
        onPointerUp={onDragEnd}
        onPointerCancel={onDragEnd}
      >
        <GripVertical size={15} className="pointer-events-none" />
      </div>
      <button
        aria-label="戳一戳鲸鱼娘"
        className="shrink-0 flex"
        onClick={onPoke}
      >
        <MascotRenderer
          state={mascotState}
          manifest={skin}
          size={68}
          paused={paused}
        />
      </button>
      {speechBubble && (
        <span role="status" data-testid="hud-speech-bubble" className="speech">
          {speechBubble}
        </span>
      )}
      <div className="capsule-body">
        {task && stage && eta ? (
          <>
            <div className="capsule-row">
              {task.is_pinned && <Pin size={12} />}
              <strong className="truncate" title={task.branch ?? task.title}>
                {formatAgentLabel(task.agent)}
              </strong>
              <span data-testid="hud-eta-display" title={eta.rangeTooltip}>
                {task.status === "waiting" || task.status === "stalled"
                  ? getSessionPalette(task).statusLabel
                  : eta.primary}
              </span>
              {sessions.length > 1 && (
                <button
                  data-testid="hud-parallel-badge"
                  aria-expanded={hudMode === "queue"}
                  aria-label={`并行任务队列，共 ${sessions.length} 个任务`}
                  onClick={onToggleQueue}
                >
                  +{sessions.length - 1}
                </button>
              )}
            </div>
            <button
              className="capsule-row stage"
              onClick={onToggleDetail}
              aria-expanded={hudMode === "detail"}
              title={`${task.title} · ${stage.label}`}
            >
              <span className="truncate">{stage.label}</span>
              {eta.overrunBadge && (
                <span data-testid="hud-overrun-badge">{eta.overrunBadge}</span>
              )}
              <span>{Math.round(stage.progress_pct)}%</span>
              <ChevronDown size={13} />
            </button>
            <div
              className="dual"
              title={`当前阶段 ${Math.round(stage.progress_pct)}% · 本轮总进度 ${Math.round(task.turn_progress.progress_pct)}%`}
            >
              <div>
                <div
                  data-testid="hud-stage-bar"
                  style={{ width: stage.progress_pct + "%" }}
                />
              </div>
              <div>
                <div
                  data-testid="hud-turn-bar"
                  style={{ width: task.turn_progress.progress_pct + "%" }}
                />
              </div>
            </div>
          </>
        ) : (
          <>
            <strong>深潜待命中…zzZ</strong>
            <div className="mt-1 text-xs text-sky-300">
              <button onClick={onStartDemo}>体验演示模式</button>
            </div>
          </>
        )}
      </div>
      <div className="capsule-tools">
        <button
          onClick={onOpenDashboard}
          aria-label="打开历史分析看板"
          title="分析与设置"
        >
          <ChartNoAxesColumn size={16} />
        </button>
        {allowPeek && (
          <button
            onClick={onToggleEdgePeek}
            aria-label="贴边半隐藏"
            title="贴边半隐藏"
          >
            <PanelRightClose size={15} />
          </button>
        )}
      </div>
    </div>
  );
}

export default FocusCapsule;
