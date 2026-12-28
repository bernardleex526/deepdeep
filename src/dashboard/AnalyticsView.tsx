import { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  BarChart3,
  CheckCircle2,
  Clock,
  Cpu,
  Filter,
  Layers,
  RefreshCw,
  RotateCcw,
  Target,
  Terminal,
  TrendingUp,
} from "lucide-react";
import { getAnalytics, retrainBaseline } from "../api/tauri";
import {
  agentKindKey,
  formatAgentLabel,
  type AccuracyPoint,
  type AnalyticsFilter,
  type AnalyticsReport,
  type RetrainSummary,
  type StageBreakdownItem,
  type StageKind,
} from "../types/ipc";
import {
  STAGE_DISPLAY_ORDER,
  STAGE_META,
  formatDuration,
  formatRepoShort,
  formatSeconds,
} from "./format";

export interface AnalyticsViewProps {
  onNavigateHistory?: (repoId?: string) => void;
}

const TIME_RANGE_OPTIONS: Array<{ label: string; days: number | null }> = [
  { label: "7 天", days: 7 },
  { label: "30 天", days: 30 },
  { label: "90 天", days: 90 },
  { label: "全部", days: null },
];

function evaluateP80Health(coverage: number): {
  label: string;
  badgeClass: string;
  barClass: string;
  isHealthy: boolean;
} {
  if (coverage >= 0.75 && coverage <= 0.85) {
    return {
      label: "健康目标区间 (75–85%)",
      badgeClass: "bg-emerald-500/15 text-emerald-300 border-emerald-400/35",
      barClass: "bg-whale-verifying",
      isHealthy: true,
    };
  }
  if (coverage > 0.85) {
    return {
      label: "偏保守 (>85%)",
      badgeClass: "bg-sky-500/15 text-sky-300 border-sky-400/35",
      barClass: "bg-whale-coding",
      isHealthy: false,
    };
  }
  return {
    label: "覆盖偏低 (<75% · 建议重训)",
    badgeClass: "bg-amber-500/15 text-amber-300 border-amber-400/35",
    barClass: "bg-whale-approval",
    isHealthy: false,
  };
}

function AccuracyDualChart({ points }: { points: AccuracyPoint[] }) {
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);

  if (points.length === 0) {
    return (
      <div className="flex h-52 items-center justify-center rounded-xl border border-dashed border-abyss-700 bg-abyss-950/60 text-xs text-slate-400">
        当前筛选条件下暂无预测快照趋势数据
      </div>
    );
  }

  const width = 620;
  const height = 220;
  const padLeft = 46;
  const padRight = 46;
  const padTop = 20;
  const padBottom = 34;
  const innerW = width - padLeft - padRight;
  const innerH = height - padTop - padBottom;

  const maeValuesSec = points.map((p) => p.mae_ms / 1000);
  const maxMae = Math.max(15, Math.ceil((Math.max(...maeValuesSec) * 1.18) / 5) * 5);
  const minMae = 0;

  const p80Min = 0.5;
  const p80Max = 1.0;

  const xAt = (idx: number) => {
    if (points.length === 1) return padLeft + innerW / 2;
    return padLeft + (idx / (points.length - 1)) * innerW;
  };

  const yMae = (sec: number) => {
    const ratio = (sec - minMae) / Math.max(1, maxMae - minMae);
    return padTop + innerH - ratio * innerH;
  };

  const yP80 = (cov: number) => {
    const clamped = Math.max(p80Min, Math.min(p80Max, cov));
    const ratio = (clamped - p80Min) / (p80Max - p80Min);
    return padTop + innerH - ratio * innerH;
  };

  const maeCoords = points.map((p, idx) => ({
    x: xAt(idx),
    y: yMae(p.mae_ms / 1000),
  }));
  const p80Coords = points.map((p, idx) => ({
    x: xAt(idx),
    y: yP80(p.p80_coverage),
  }));

  const maePolyline = maeCoords.map((c) => `${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(" ");
  const p80Polyline = p80Coords.map((c) => `${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(" ");
  const maeAreaPath =
    maeCoords.length > 0
      ? `M ${maeCoords[0].x.toFixed(1)},${(padTop + innerH).toFixed(1)} ` +
        maeCoords.map((c) => `L ${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(" ") +
        ` L ${maeCoords[maeCoords.length - 1].x.toFixed(1)},${(padTop + innerH).toFixed(1)} Z`
      : "";

  const healthyTopY = yP80(0.85);
  const healthyBottomY = yP80(0.75);
  const healthyBandHeight = Math.max(2, healthyBottomY - healthyTopY);

  const activeIndex = hoveredIdx !== null ? hoveredIdx : points.length - 1;
  const activePoint = points[activeIndex];

  const tickStep = Math.max(1, Math.ceil(points.length / 6));

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
        <div className="flex flex-wrap items-center gap-4 text-slate-300">
          <span className="inline-flex items-center gap-1.5">
            <span className="h-2.5 w-2.5 rounded-full bg-whale-coding" />
            每日 MAE（秒，左轴）
          </span>
          <span className="inline-flex items-center gap-1.5">
            <span className="h-2.5 w-2.5 rounded-full bg-whale-verifying" />
            P80 覆盖率（%，右轴）
          </span>
          <span className="inline-flex items-center gap-1.5 text-emerald-300/90">
            <span className="h-2.5 w-4 rounded-sm border border-emerald-400/40 bg-emerald-400/20" />
            健康目标带 75%–85%
          </span>
        </div>

        {activePoint && (
          <div className="flex items-center gap-3 rounded-lg border border-abyss-700/80 bg-abyss-950/90 px-2.5 py-1 font-mono text-[11px] text-slate-200">
            <span className="text-slate-400">{activePoint.date}</span>
            <span className="text-whale-coding">
              MAE {(activePoint.mae_ms / 1000).toFixed(1)}s
            </span>
            <span className="text-whale-verifying">
              P80 {(activePoint.p80_coverage * 100).toFixed(1)}%
            </span>
            <span className="text-slate-400">
              {activePoint.snapshot_count} 快照
            </span>
          </div>
        )}
      </div>

      <div className="w-full overflow-x-auto">
        <svg
          viewBox={`0 0 ${width} ${height}`}
          role="img"
          aria-label="ETA 预测准确度与 P80 覆盖率趋势图"
          className="h-56 w-full min-w-[460px] select-none"
        >
          <defs>
            <linearGradient id="deepdeep-mae-area" x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor="#38bdf8" stopOpacity="0.30" />
              <stop offset="100%" stopColor="#38bdf8" stopOpacity="0.02" />
            </linearGradient>
          </defs>

          {/* Horizontal gridlines */}
          {[0, 0.25, 0.5, 0.75, 1].map((t) => {
            const y = padTop + innerH * (1 - t);
            const maeTick = Math.round(maxMae * t);
            const p80Tick = Math.round((p80Min + (p80Max - p80Min) * t) * 100);
            return (
              <g key={t}>
                <line
                  x1={padLeft}
                  y1={y}
                  x2={width - padRight}
                  y2={y}
                  stroke="rgba(148,163,184,0.12)"
                  strokeDasharray="3 4"
                />
                <text
                  x={padLeft - 8}
                  y={y + 3.5}
                  textAnchor="end"
                  fill="#7dd3fc"
                  fontSize="10"
                  fontFamily="var(--font-mono)"
                >
                  {maeTick}s
                </text>
                <text
                  x={width - padRight + 8}
                  y={y + 3.5}
                  textAnchor="start"
                  fill="#6ee7b7"
                  fontSize="10"
                  fontFamily="var(--font-mono)"
                >
                  {p80Tick}%
                </text>
              </g>
            );
          })}

          {/* P80 healthy target zone 75%–85% */}
          <rect
            x={padLeft}
            y={healthyTopY}
            width={innerW}
            height={healthyBandHeight}
            fill="rgba(52, 211, 153, 0.12)"
            stroke="rgba(52, 211, 153, 0.35)"
            strokeDasharray="4 3"
          />

          {/* MAE area & line */}
          {maeAreaPath && <path d={maeAreaPath} fill="url(#deepdeep-mae-area)" />}
          <polyline
            fill="none"
            stroke="#38bdf8"
            strokeWidth="2.2"
            strokeLinejoin="round"
            strokeLinecap="round"
            points={maePolyline}
          />

          {/* P80 coverage line */}
          <polyline
            fill="none"
            stroke="#34d399"
            strokeWidth="2.2"
            strokeLinejoin="round"
            strokeLinecap="round"
            points={p80Polyline}
          />

          {/* Data points & X-axis labels */}
          {points.map((pt, idx) => {
            const mc = maeCoords[idx];
            const pc = p80Coords[idx];
            const isHovered = hoveredIdx === idx;
            const showLabel =
              idx === 0 || idx === points.length - 1 || idx % tickStep === 0;

            return (
              <g
                key={pt.date}
                onMouseEnter={() => setHoveredIdx(idx)}
                onMouseLeave={() => setHoveredIdx(null)}
                className="cursor-pointer"
              >
                {isHovered && (
                  <line
                    x1={mc.x}
                    y1={padTop}
                    x2={mc.x}
                    y2={padTop + innerH}
                    stroke="rgba(148,163,184,0.35)"
                    strokeWidth="1"
                  />
                )}
                <circle
                  cx={mc.x}
                  cy={mc.y}
                  r={isHovered ? 5 : 3}
                  fill="#081226"
                  stroke="#38bdf8"
                  strokeWidth="2"
                />
                <circle
                  cx={pc.x}
                  cy={pc.y}
                  r={isHovered ? 5 : 3}
                  fill="#081226"
                  stroke="#34d399"
                  strokeWidth="2"
                />
                {/* Invisible wider hit target */}
                <rect
                  x={mc.x - 12}
                  y={padTop}
                  width={24}
                  height={innerH}
                  fill="transparent"
                />
                {showLabel && (
                  <text
                    x={mc.x}
                    y={height - 10}
                    textAnchor="middle"
                    fill="#94a3b8"
                    fontSize="10"
                    fontFamily="var(--font-mono)"
                  >
                    {pt.date.slice(5)}
                  </text>
                )}
              </g>
            );
          })}
        </svg>
      </div>
    </div>
  );
}

export function AnalyticsView({ onNavigateHistory }: AnalyticsViewProps) {
  const [filter, setFilter] = useState<AnalyticsFilter>({
    repo_id: null,
    agent: null,
    model: null,
    days: 30,
  });
  const [report, setReport] = useState<AnalyticsReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [retraining, setRetraining] = useState(false);
  const [retrainToast, setRetrainToast] = useState<RetrainSummary | null>(null);
  const [hoveredStage, setHoveredStage] = useState<StageKind | null>(null);
  const [refreshSeq, setRefreshSeq] = useState(0);
  const isMountedRef = useRef(true);

  useEffect(() => {
    isMountedRef.current = true;
    return () => {
      isMountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);

    void getAnalytics(filter)
      .then((data) => {
        if (active) {
          setReport(data);
          setLoading(false);
        }
      })
      .catch((err) => {
        if (active) {
          setError(err instanceof Error ? err.message : "加载统计分析数据失败");
          setLoading(false);
        }
      });

    return () => {
      active = false;
    };
  }, [filter, refreshSeq]);

  const handleRetrain = async () => {
    if (retraining) return;
    setRetraining(true);
    setRetrainToast(null);
    setError(null);
    try {
      const summary = await retrainBaseline();
      if (!isMountedRef.current) return;
      setRetrainToast(summary);
      setRefreshSeq((n) => n + 1);
    } catch (err) {
      if (!isMountedRef.current) return;
      setError(err instanceof Error ? err.message : "基线重训失败");
    } finally {
      if (isMountedRef.current) {
        setRetraining(false);
      }
    }
  };

  const hasActiveFilter = Boolean(
    filter.repo_id || filter.agent || filter.model || filter.days !== null,
  );

  const orderedStages = useMemo<StageBreakdownItem[]>(() => {
    const map = new Map<StageKind, StageBreakdownItem>();
    for (const item of report?.stage_breakdown ?? []) {
      map.set(item.stage_kind, item);
    }
    return STAGE_DISPLAY_ORDER.map((kind) => {
      const existing = map.get(kind);
      if (existing) return existing;
      return {
        stage_kind: kind,
        avg_duration_ms: 0,
        p50_duration_ms: 0,
        p80_duration_ms: 0,
        share_pct: 0,
        sample_count: 0,
      };
    });
  }, [report]);

  const sortedCommands = useMemo(() => {
    return [...(report?.slowest_commands ?? [])].sort(
      (a, b) => b.p80_ms - a.p80_ms,
    );
  }, [report]);

  const p80Coverage = report?.overall_p80_coverage ?? 0;
  const p80Health = evaluateP80Health(p80Coverage);

  return (
    <div className="space-y-6">
      {/* Filter Bar + Retrain Action */}
      <section
        aria-label="统计筛选栏"
        className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-4 shadow-lg backdrop-blur-sm"
      >
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex flex-wrap items-center gap-2.5">
            <span className="inline-flex items-center gap-1.5 text-xs font-medium text-sky-300/90">
              <Filter className="h-3.5 w-3.5" />
              多维筛选
            </span>

            {/* Repo selector */}
            <select
              aria-label="按项目筛选"
              value={filter.repo_id ?? ""}
              onChange={(e) =>
                setFilter((prev) => ({
                  ...prev,
                  repo_id: e.target.value || null,
                }))
              }
              className="rounded-lg border border-abyss-700 bg-abyss-950 px-3 py-1.5 text-xs text-slate-200 outline-none transition focus:border-whale-coding"
            >
              <option value="">全部项目 / Repo</option>
              {(report?.available_repos ?? []).map((repo) => (
                <option key={repo} value={repo}>
                  {formatRepoShort(repo)}
                </option>
              ))}
            </select>

            {/* Agent selector */}
            <select
              aria-label="按 Agent 筛选"
              value={filter.agent ? agentKindKey(filter.agent) : ""}
              onChange={(e) => {
                const selectedKey = e.target.value;
                const matchedAgent = selectedKey
                  ? (report?.available_agents.find(
                      (ag) => agentKindKey(ag) === selectedKey,
                    ) ?? null)
                  : null;
                setFilter((prev) => ({
                  ...prev,
                  agent: matchedAgent,
                }));
              }}
              className="rounded-lg border border-abyss-700 bg-abyss-950 px-3 py-1.5 text-xs text-slate-200 outline-none transition focus:border-whale-coding"
            >
              <option value="">全部 Agent</option>
              {(report?.available_agents ?? []).map((ag) => {
                const key = agentKindKey(ag);
                return (
                  <option key={key} value={key}>
                    {formatAgentLabel(ag)}
                  </option>
                );
              })}
            </select>

            {/* Model selector */}
            <select
              aria-label="按模型筛选"
              value={filter.model ?? ""}
              onChange={(e) =>
                setFilter((prev) => ({
                  ...prev,
                  model: e.target.value || null,
                }))
              }
              className="rounded-lg border border-abyss-700 bg-abyss-950 px-3 py-1.5 text-xs text-slate-200 outline-none transition focus:border-whale-coding"
            >
              <option value="">全部模型</option>
              {(report?.available_models ?? []).map((model) => (
                <option key={model} value={model}>
                  {model}
                </option>
              ))}
            </select>

            {/* Time range pills */}
            <div
              role="group"
              aria-label="时间范围"
              className="inline-flex rounded-lg border border-abyss-700 bg-abyss-950 p-0.5"
            >
              {TIME_RANGE_OPTIONS.map((opt) => {
                const selected = (filter.days ?? null) === opt.days;
                return (
                  <button
                    key={opt.label}
                    type="button"
                    aria-pressed={selected}
                    onClick={() =>
                      setFilter((prev) => ({ ...prev, days: opt.days }))
                    }
                    className={`rounded-md px-2.5 py-1 text-xs font-medium transition ${
                      selected
                        ? "bg-whale-coding/20 text-sky-200 shadow-sm ring-1 ring-whale-coding/40"
                        : "text-slate-400 hover:text-slate-200"
                    }`}
                  >
                    {opt.label}
                  </button>
                );
              })}
            </div>

            {hasActiveFilter && (
              <button
                type="button"
                onClick={() =>
                  setFilter({
                    repo_id: null,
                    agent: null,
                    model: null,
                    days: null,
                  })
                }
                className="inline-flex items-center gap-1 rounded-lg px-2 py-1.5 text-xs text-slate-400 transition hover:bg-abyss-800 hover:text-slate-200"
              >
                <RotateCcw className="h-3.5 w-3.5" />
                重置
              </button>
            )}
          </div>

          <button
            type="button"
            onClick={() => void handleRetrain()}
            disabled={retraining}
            className="inline-flex items-center gap-2 rounded-xl border border-sky-400/35 bg-sky-500/15 px-3.5 py-2 text-xs font-medium text-sky-200 transition hover:bg-sky-500/25 disabled:cursor-not-allowed disabled:opacity-60"
          >
            <RefreshCw
              className={`h-3.5 w-3.5 ${retraining ? "animate-spin" : ""}`}
            />
            {retraining ? "正在重训本地基线…" : "重新训练本地基线"}
          </button>
        </div>

        {retrainToast && (
          <div
            role="status"
            className="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-emerald-400/35 bg-emerald-500/10 px-3.5 py-2 text-xs text-emerald-200"
          >
            <span className="inline-flex items-center gap-2">
              <CheckCircle2 className="h-4 w-4 text-emerald-300" />
              本地基线重训完成：已更新{" "}
              <strong className="font-mono">{retrainToast.buckets_updated}</strong>{" "}
              个分桶、{" "}
              <strong className="font-mono">{retrainToast.commands_updated}</strong>{" "}
              条命令统计，处理{" "}
              <strong className="font-mono">
                {retrainToast.sessions_processed}
              </strong>{" "}
              个历史会话（耗时 {retrainToast.duration_ms}ms）。
            </span>
            <button
              type="button"
              onClick={() => setRetrainToast(null)}
              className="text-emerald-300/80 hover:text-emerald-100"
            >
              关闭
            </button>
          </div>
        )}

        {error && (
          <div
            role="alert"
            className="mt-3 rounded-xl border border-rose-400/35 bg-rose-500/10 px-3.5 py-2 text-xs text-rose-200"
          >
            {error}
          </div>
        )}
      </section>

      {/* Top KPI Summary Cards */}
      <section
        aria-label="核心指标总览"
        className="grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-5"
      >
        <div className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-4 shadow-md">
          <div className="flex items-center justify-between text-xs text-slate-400">
            <span>总会话数</span>
            <Layers className="h-4 w-4 text-whale-exploring" />
          </div>
          <div
            data-testid="kpi-total-sessions"
            className="mt-2 font-mono text-2xl font-semibold text-slate-50"
          >
            {loading && !report ? "—" : (report?.total_sessions ?? 0)}
          </div>
          <p className="mt-1 text-[11px] text-slate-400">
            本地 SQLite 归档任务数
          </p>
        </div>

        <div className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-4 shadow-md">
          <div className="flex items-center justify-between text-xs text-slate-400">
            <span>总轮次数</span>
            <Activity className="h-4 w-4 text-whale-planning" />
          </div>
          <div
            data-testid="kpi-total-turns"
            className="mt-2 font-mono text-2xl font-semibold text-slate-50"
          >
            {loading && !report ? "—" : (report?.total_turns ?? 0)}
          </div>
          <p className="mt-1 text-[11px] text-slate-400">
            累计跟踪 Prompt → Turn 闭环
          </p>
        </div>

        <div className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-4 shadow-md">
          <div className="flex items-center justify-between text-xs text-slate-400">
            <span>平均轮次耗时</span>
            <Clock className="h-4 w-4 text-whale-coding" />
          </div>
          <div
            data-testid="kpi-avg-turn-duration"
            className="mt-2 font-mono text-2xl font-semibold text-slate-50"
          >
            {loading && !report
              ? "—"
              : formatDuration(report?.avg_turn_duration_ms)}
          </div>
          <p className="mt-1 text-[11px] text-slate-400">
            涵盖探索、实现与测试验证
          </p>
        </div>

        <div className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-4 shadow-md">
          <div className="flex items-center justify-between text-xs text-slate-400">
            <span>预测 MAE</span>
            <Cpu className="h-4 w-4 text-sky-300" />
          </div>
          <div
            data-testid="kpi-mae"
            className="mt-2 font-mono text-2xl font-semibold text-sky-200"
          >
            {loading && !report ? "—" : formatSeconds(report?.overall_mae_ms)}
          </div>
          <p className="mt-1 text-[11px] text-slate-400">
            平均绝对偏离秒数（越低越准）
          </p>
        </div>

        <div
          className={`rounded-2xl border p-4 shadow-md ${
            p80Health.isHealthy
              ? "border-emerald-400/40 bg-emerald-950/25"
              : "border-abyss-700/80 bg-abyss-900/80"
          }`}
        >
          <div className="flex items-center justify-between text-xs text-slate-300">
            <span>P80 区间覆盖率</span>
            <Target className="h-4 w-4 text-whale-verifying" />
          </div>
          <div
            data-testid="kpi-p80-coverage"
            className="mt-2 flex items-baseline gap-2"
          >
            <span className="font-mono text-2xl font-semibold text-emerald-200">
              {loading && !report
                ? "—"
                : `${(p80Coverage * 100).toFixed(1)}%`}
            </span>
          </div>
          {/* Mini 75%–85% target zone meter */}
          <div className="relative mt-2 h-2 w-full overflow-hidden rounded-full bg-abyss-950">
            <div
              className="absolute top-0 bottom-0 bg-emerald-400/25 ring-1 ring-emerald-400/40"
              style={{ left: "75%", width: "10%" }}
              title="健康目标区间 75%–85%"
            />
            <div
              className={`h-full rounded-full transition-all duration-300 ${p80Health.barClass}`}
              style={{ width: `${Math.min(100, Math.max(0, p80Coverage * 100))}%` }}
            />
          </div>
          <div className="mt-1.5">
            <span
              className={`inline-block rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${p80Health.badgeClass}`}
            >
              {p80Health.label}
            </span>
          </div>
        </div>
      </section>

      {/* Main Middle Grid: Stage Breakdown + Accuracy Trend */}
      <div className="grid grid-cols-1 gap-6 xl:grid-cols-12">
        {/* Stage Time Breakdown */}
        <section className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg xl:col-span-6">
          <div className="flex items-center justify-between gap-2">
            <div>
              <h2 className="flex items-center gap-2 text-sm font-semibold text-slate-100">
                <BarChart3 className="h-4 w-4 text-whale-coding" />
                阶段耗时占比拆解
              </h2>
              <p className="mt-0.5 text-xs text-slate-400">
                识别时间主要花在代码探索、实现编码还是构建测试验证
              </p>
            </div>
            <span className="rounded-full border border-abyss-700 bg-abyss-950 px-2.5 py-0.5 text-[11px] text-slate-400">
              6 阶段视图
            </span>
          </div>

          {/* Horizontal Stacked Composition Bar */}
          <div className="mt-4">
            <div
              role="img"
              aria-label="各阶段耗时堆叠占比条"
              className="flex h-4 w-full overflow-hidden rounded-full bg-abyss-950 p-0.5 ring-1 ring-abyss-700/80"
            >
              {orderedStages.map((item) => {
                if (item.share_pct <= 0) return null;
                const meta = STAGE_META[item.stage_kind];
                const isActive =
                  hoveredStage === null || hoveredStage === item.stage_kind;
                return (
                  <div
                    key={item.stage_kind}
                    onMouseEnter={() => setHoveredStage(item.stage_kind)}
                    onMouseLeave={() => setHoveredStage(null)}
                    style={{
                      width: `${item.share_pct}%`,
                      backgroundColor: meta.hex,
                      opacity: isActive ? 1 : 0.35,
                    }}
                    title={`${meta.label} (${meta.enLabel}): ${item.share_pct}%`}
                    className="h-full transition-all duration-200 first:rounded-l-full last:rounded-r-full"
                  />
                );
              })}
            </div>
          </div>

          {/* Per-stage horizontal bars & quantile stats */}
          <div className="mt-4 space-y-2.5">
            {orderedStages.map((item) => {
              const meta = STAGE_META[item.stage_kind];
              const isHighlighted = hoveredStage === item.stage_kind;
              return (
                <div
                  key={item.stage_kind}
                  onMouseEnter={() => setHoveredStage(item.stage_kind)}
                  onMouseLeave={() => setHoveredStage(null)}
                  className={`rounded-xl border px-3 py-2.5 transition ${
                    isHighlighted
                      ? "border-sky-400/40 bg-abyss-850/95"
                      : "border-abyss-800/90 bg-abyss-950/60"
                  }`}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                    <div className="flex items-center gap-2">
                      <span
                        className="h-2.5 w-2.5 rounded-full"
                        style={{ backgroundColor: meta.hex }}
                      />
                      <span className="font-medium text-slate-100">
                        {meta.label}
                      </span>
                      <span className="font-mono text-[11px] text-slate-400">
                        {meta.enLabel}
                      </span>
                    </div>
                    <div className="flex items-center gap-3 font-mono text-[11px]">
                      <span className="text-slate-300">
                        均值 {formatDuration(item.avg_duration_ms)}
                      </span>
                      <span className="text-slate-400">
                        P50 {formatDuration(item.p50_duration_ms)}
                      </span>
                      <span className="text-sky-300">
                        P80 {formatDuration(item.p80_duration_ms)}
                      </span>
                      <span className="w-11 text-right font-semibold text-slate-100">
                        {item.share_pct.toFixed(1)}%
                      </span>
                    </div>
                  </div>
                  <div className="mt-2 flex items-center gap-2">
                    <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-abyss-800">
                      <div
                        className="h-full rounded-full transition-all duration-300"
                        style={{
                          width: `${Math.min(100, item.share_pct)}%`,
                          backgroundColor: meta.hex,
                        }}
                      />
                    </div>
                    <span className="w-16 text-right font-mono text-[10px] text-slate-500">
                      n={item.sample_count}
                    </span>
                  </div>
                </div>
              );
            })}
          </div>
        </section>

        {/* ETA Accuracy Trend SVG Dual Chart */}
        <section className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg xl:col-span-6">
          <div className="flex items-center justify-between gap-2">
            <div>
              <h2 className="flex items-center gap-2 text-sm font-semibold text-slate-100">
                <TrendingUp className="h-4 w-4 text-whale-verifying" />
                ETA 准确度趋势复盘
              </h2>
              <p className="mt-0.5 text-xs text-slate-400">
                每日预测平均绝对误差（MAE）与 P80 诚实区间命中率走势
              </p>
            </div>
            <span className="rounded-full border border-emerald-400/30 bg-emerald-500/10 px-2.5 py-0.5 text-[11px] text-emerald-300">
              在线自适应校准
            </span>
          </div>

          <div className="mt-4">
            <AccuracyDualChart points={report?.accuracy_trend ?? []} />
          </div>

          <div className="mt-4 grid grid-cols-3 gap-2.5 rounded-xl border border-abyss-800 bg-abyss-950/60 p-3 text-xs">
            <div>
              <div className="text-[11px] text-slate-400">样本天数</div>
              <div className="mt-0.5 font-mono font-semibold text-slate-100">
                {report?.accuracy_trend.length ?? 0} 天
              </div>
            </div>
            <div>
              <div className="text-[11px] text-slate-400">最新日 MAE</div>
              <div className="mt-0.5 font-mono font-semibold text-whale-coding">
                {report && report.accuracy_trend.length > 0
                  ? formatSeconds(
                      report.accuracy_trend[report.accuracy_trend.length - 1]
                        .mae_ms,
                    )
                  : "—"}
              </div>
            </div>
            <div>
              <div className="text-[11px] text-slate-400">最新日 P80 命中</div>
              <div className="mt-0.5 font-mono font-semibold text-whale-verifying">
                {report && report.accuracy_trend.length > 0
                  ? `${(
                      report.accuracy_trend[report.accuracy_trend.length - 1]
                        .p80_coverage * 100
                    ).toFixed(1)}%`
                  : "—"}
              </div>
            </div>
          </div>
        </section>
      </div>

      {/* Slowest Commands Leaderboard */}
      <section className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="flex items-center gap-2 text-sm font-semibold text-slate-100">
              <Terminal className="h-4 w-4 text-whale-approval" />
              最慢命令与高重试瓶颈榜
            </h2>
            <p className="mt-0.5 text-xs text-slate-400">
              按归一化命令签名（command_sig）统计各仓库 P50 / P80 耗时及失败率
            </p>
          </div>
          {onNavigateHistory && (
            <button
              type="button"
              onClick={() => onNavigateHistory(filter.repo_id ?? undefined)}
              className="rounded-lg border border-abyss-700 bg-abyss-950 px-3 py-1.5 text-xs text-sky-300 transition hover:border-sky-400/40 hover:bg-abyss-850"
            >
              前往历史复盘查看轨迹 →
            </button>
          )}
        </div>

        <div className="mt-4 overflow-x-auto">
          {sortedCommands.length === 0 ? (
            <div className="rounded-xl border border-dashed border-abyss-700 bg-abyss-950/60 py-8 text-center text-xs text-slate-400">
              当前筛选条件下暂无命令耗时记录
            </div>
          ) : (
            <table className="w-full min-w-[640px] border-collapse text-left text-xs">
              <thead>
                <tr className="border-b border-abyss-700/80 text-[11px] uppercase tracking-wider text-slate-400">
                  <th className="py-2.5 pr-4 font-medium">命令签名</th>
                  <th className="py-2.5 pr-4 font-medium">所属仓库</th>
                  <th className="py-2.5 pr-4 text-right font-medium">P50</th>
                  <th className="py-2.5 pr-4 text-right font-medium">P80</th>
                  <th className="py-2.5 pr-4 text-right font-medium">样本量</th>
                  <th className="w-48 py-2.5 font-medium">失败 / 重试率</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-abyss-800/80">
                {sortedCommands.map((cmd) => {
                  const failPct = Math.round(cmd.fail_rate * 100);
                  const failBarColor =
                    failPct >= 20
                      ? "bg-whale-alert"
                      : failPct >= 10
                        ? "bg-whale-approval"
                        : "bg-whale-verifying";
                  return (
                    <tr
                      key={`${cmd.repo_id}::${cmd.command_sig}`}
                      className="transition hover:bg-abyss-850/70"
                    >
                      <td className="py-3 pr-4">
                        <code className="rounded-md border border-abyss-700 bg-abyss-950 px-2 py-1 font-mono text-[11px] text-sky-200">
                          {cmd.command_sig}
                        </code>
                      </td>
                      <td
                        className="py-3 pr-4 text-slate-300"
                        title={cmd.repo_id}
                      >
                        {formatRepoShort(cmd.repo_id)}
                      </td>
                      <td className="py-3 pr-4 text-right font-mono text-slate-300">
                        {formatDuration(cmd.p50_ms)}
                      </td>
                      <td className="py-3 pr-4 text-right font-mono font-semibold text-amber-200">
                        {formatDuration(cmd.p80_ms)}
                      </td>
                      <td className="py-3 pr-4 text-right font-mono text-slate-400">
                        {cmd.sample_count}
                      </td>
                      <td className="py-3">
                        <div className="flex items-center gap-2.5">
                          <div className="h-2 flex-1 overflow-hidden rounded-full bg-abyss-950">
                            <div
                              className={`h-full rounded-full ${failBarColor}`}
                              style={{
                                width: `${Math.min(100, Math.max(4, failPct))}%`,
                              }}
                            />
                          </div>
                          <span
                            className={`w-10 text-right font-mono text-[11px] font-medium ${
                              failPct >= 20
                                ? "text-rose-300"
                                : failPct >= 10
                                  ? "text-amber-300"
                                  : "text-emerald-300"
                            }`}
                          >
                            {failPct}%
                          </span>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>
      </section>
    </div>
  );
}

export default AnalyticsView;
