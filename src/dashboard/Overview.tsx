import { useEffect, useRef, useState } from "react";
import {
  ArrowUpRight,
  ChevronDown,
  ChevronRight,
  Clock3,
  CodeXml,
  ExternalLink,
  GitBranch,
  Layers,
  ListFilter,
  Moon,
  Pin,
  PlayCircle,
  Timer,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";
import { setDemoMode, updateSettings } from "../api/tauri";
import { useHud, type HudAppProps } from "../hud/HudApp";
import {
  formatDurationShort,
  formatHonestEta,
  getSessionPalette,
} from "../hud/format";
import { MascotRenderer } from "../hud/mascot/MascotRenderer";
import {
  formatAgentLabel,
  type AgentKind,
  type SessionProgressView,
} from "../types/ipc";
import { DEMO_SCENARIOS, STAGE_META } from "./format";

function AgentIcon({ agent }: { agent: AgentKind }) {
  return (
    <span className="agent-icon" aria-hidden="true">
      {agent === "claude_code" ? (
        <svg viewBox="0 0 32 32" width="28">
          {Array.from({ length: 13 }, (_, i) => (
            <path
              key={i}
              fill="#d97754"
              transform={`rotate(${(i * 360) / 13} 16 16)`}
              d={`M14 17L15 ${(i % 3) + 1}l2.7 -.4L18 17Z`}
            />
          ))}
        </svg>
      ) : agent === "codex" ? (
        <svg
          viewBox="0 0 32 32"
          width="29"
          fill="none"
          stroke="white"
          strokeWidth="2.2"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <rect
            x="1"
            y="1"
            width="30"
            height="30"
            rx="9"
            fill="#202936"
            stroke="none"
          />
          <path d="m8.5 11 5 5-5 5M16 21h7" />
        </svg>
      ) : agent === "antigravity" ? (
        <svg
          viewBox="0 0 32 32"
          width="28"
          fill="none"
          strokeWidth="5"
          strokeLinecap="round"
        >
          <path d="M3 25C9 24 10 7 16 7" stroke="#4385fc" />
          <path d="M16 7C21 7 22 19 26 23" stroke="#f15b50" />
          <path d="m26 23 3 2" stroke="#ffb634" />
        </svg>
      ) : (
        <CodeXml size={22} />
      )}
    </span>
  );
}

function timeLeft(task: SessionProgressView) {
  if (task.status === "waiting") return "等待审批";
  if (task.status === "stalled") return "等待恢复";
  const turn = task.turn_progress;
  return formatHonestEta(
    turn.eta_p50_ms,
    turn.eta_low_ms,
    turn.eta_high_ms,
    task.confidence,
    task.stage_progress.is_overrun,
    0,
    task.status === "done",
  ).primary;
}

function phase(task: SessionProgressView) {
  return task.anomaly
    ? getSessionPalette(task).statusLabel
    : STAGE_META[task.stage_progress.stage_kind].label;
}

export function Overview({
  embedded,
  onOpenDashboard,
}: HudAppProps & { embedded: boolean }) {
  const {
    snapshot,
    sessions,
    focusSession: focus,
    activeSkin,
    effectiveMascotState,
    speechBubble,
    reducedMotion,
    alertBanner,
    detailPanel,
    detailSession,
    focusFeedback,
    handlePoke,
    handleSelectFromQueue,
    handleToggleDetail,
    handlePinSession,
    handleFocusWindow,
    handleDismissSession,
    changeMode,
  } = useHud({ onOpenDashboard }, true);
  const [filter, setFilter] = useState("all");
  const dialog = useRef<HTMLDialogElement>(null);
  const showingDetail = Boolean(detailPanel);

  useEffect(() => {
    if (showingDetail) dialog.current?.showModal();
    else if (dialog.current?.open) dialog.current.close();
  }, [showingDetail]);

  const tasks =
    filter === "all"
      ? sessions
      : sessions.filter((task) =>
          filter === "attention" ? task.anomaly : task.status === filter,
        );
  const progress = focus ? Math.round(focus.turn_progress.progress_pct) : 0;

  return (
    <div className="overview" data-reduced-motion={reducedMotion}>
      <section className="feature" aria-label="焦点任务">
        <div className="feature-copy">
          {focus ? (
            <>
              <div className="identity">
                <AgentIcon agent={focus.agent} />
                <strong>{formatAgentLabel(focus.agent)}</strong>
                <i />
                <GitBranch size={15} />
                <span className="truncate">
                  {focus.branch || focus.repo_name}
                </span>
              </div>
              <h1 title={focus.title}>{focus.title}</h1>
              <div className="progress-label">
                <span className="truncate">{focus.stage_progress.label}</span>
                <b title="本轮总进度">{progress}%</b>
              </div>
              <div
                className="track"
                role="progressbar"
                aria-label="本轮总进度"
                aria-valuenow={progress}
              >
                <div style={{ width: `${progress}%` }} />
              </div>
              <div className="timing">
                <span>
                  <Clock3 size={15} />
                  已用 {formatDurationShort(focus.turn_progress.elapsed_ms)}
                </span>
                <span>
                  <Timer size={16} />
                  {focus.status === "running" && "预计剩余 "}
                  {timeLeft(focus)}
                </span>
              </div>
              <div className="feature-actions">
                <button className="primary" onClick={handleToggleDetail}>
                  任务详情 <ChevronRight size={16} />
                </button>
                <button onClick={() => handleFocusWindow(focus.session_id)}>
                  <ExternalLink size={15} />
                  {focus.status === "waiting" ? "前往审批" : "切换窗口"}
                </button>
              </div>
            </>
          ) : (
            <>
              <h1>深潜待命中…</h1>
              <p>
                {embedded ? "选择下方场景，开始演示。" : "等待新的 Agent 任务"}
              </p>
              <div className="feature-actions">
                {embedded ? (
                  <button
                    className="primary"
                    onClick={() => void setDemoMode(true, "orca_parallel")}
                  >
                    开始演示
                  </button>
                ) : (
                  <button onClick={() => onOpenDashboard?.("settings")}>
                    设置集成 <ArrowUpRight size={16} />
                  </button>
                )}
              </div>
            </>
          )}
        </div>
        <button
          className="companion"
          aria-label="戳一戳鲸鱼娘"
          onClick={handlePoke}
        >
          <MascotRenderer
            state={effectiveMascotState}
            manifest={activeSkin}
            size={244}
            paused={reducedMotion}
          />
          {speechBubble && <span role="status">{speechBubble}</span>}
        </button>
      </section>

      <section className="queue" aria-label="任务队列">
        <header>
          <h2>
            <Layers size={20} />
            任务队列 <span>{sessions.length}</span>
          </h2>
          <label>
            <ListFilter size={16} />
            <select
              aria-label="筛选队列"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
            >
              <option value="all">全部状态</option>
              <option value="running">运行中</option>
              <option value="attention">需关注</option>
              <option value="done">已完成</option>
            </select>
            <ChevronDown size={14} />
          </label>
        </header>
        <div className="task-grid column-titles" aria-hidden="true">
          <span>Agent</span>
          <span>任务 / 分支</span>
          <span>当前阶段</span>
          <span>总进度</span>
          <span>预计剩余</span>
        </div>
        {tasks.map((task) => {
          const pct = Math.round(task.turn_progress.progress_pct);
          const pin = task.is_pinned ? "取消钉住" : "钉住";
          const status = task.anomaly ?? task.stage_progress.stage_kind;
          return (
            <div
              className="task"
              key={task.session_id}
              data-focus={focus === task}
            >
              <button
                className="task-grid"
                onClick={() => handleSelectFromQueue(task.session_id)}
              >
                <span className="agent">
                  <AgentIcon agent={task.agent} />
                  {formatAgentLabel(task.agent)}
                </span>
                <span className="subject">
                  <strong className="truncate" title={task.title}>
                    {task.title}
                  </strong>
                  <small>
                    <GitBranch size={13} />
                    <span className="truncate">
                      {task.branch || task.repo_name}
                    </span>
                  </small>
                </span>
                <span className="phase" data-phase={status}>
                  {phase(task)}
                </span>
                <span className="completion">
                  <span className="track">
                    <span style={{ width: pct + "%" }} />
                  </span>
                  {pct}%
                </span>
                <span className="remaining">{timeLeft(task)}</span>
              </button>
              <button
                className="pin"
                title={pin}
                aria-label={pin + " " + task.title}
                aria-pressed={task.is_pinned}
                onClick={() =>
                  handlePinSession(task.is_pinned ? null : task.session_id)
                }
              >
                <Pin
                  size={16}
                  fill={task.is_pinned ? "currentColor" : "none"}
                />
              </button>
              <button
                className="drill"
                aria-label={"详情 " + task.title}
                onClick={() => handleSelectFromQueue(task.session_id)}
              >
                <ChevronRight size={17} />
              </button>
            </div>
          );
        })}
        {!tasks.length && (
          <p className="empty">
            {sessions.length ? "没有符合条件的任务" : "暂无任务"}
          </p>
        )}
      </section>

      {embedded && (
        <div
          className="scenarios"
          role="toolbar"
          aria-label="模拟演示场景切换栏"
        >
          <strong>
            <PlayCircle size={17} />
            演示场景
          </strong>
          {DEMO_SCENARIOS.map((sc) => (
            <button
              key={sc.id}
              title={sc.description}
              aria-pressed={snapshot?.demo_scenario === sc.id}
              onClick={() => {
                setFilter("all");
                void setDemoMode(true, sc.id);
              }}
            >
              {sc.shortTitle}
            </button>
          ))}
          <button
            aria-pressed={snapshot?.demo_mode === false}
            onClick={() => void setDemoMode(false)}
          >
            <Moon size={14} />
            休眠
          </button>
          <button
            className="sound"
            title={snapshot?.muted ? "开启声音" : "静音"}
            aria-pressed={snapshot?.muted}
            onClick={() =>
              void updateSettings({
                notifications: { muted: !snapshot?.muted },
              })
            }
          >
            {snapshot?.muted ? <VolumeX size={18} /> : <Volume2 size={18} />}
          </button>
        </div>
      )}
      <div className="notices">
        {alertBanner}
        {focusFeedback && !showingDetail && (
          <p role="status">
            {focusFeedback.message} {focusFeedback.permission_hint}
          </p>
        )}
      </div>
      <dialog
        ref={dialog}
        className="task-dialog"
        aria-label="任务详情"
        onCancel={() => changeMode("compact")}
        onClick={(e) => {
          if (e.target === e.currentTarget) changeMode("compact");
        }}
      >
        {detailPanel}
        {detailSession && showingDetail && (
          <footer>
            <button
              onClick={() => {
                handleDismissSession(detailSession.session_id);
                changeMode("compact");
              }}
            >
              <X size={14} />
              从队列隐藏
            </button>
          </footer>
        )}
      </dialog>
    </div>
  );
}
