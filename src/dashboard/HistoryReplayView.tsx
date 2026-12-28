import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Clock,
  Code2,
  Database,
  GitBranch,
  History,
  ListChecks,
  Search,
  Sparkles,
  Target,
  Terminal,
  Wrench,
} from "lucide-react";
import { getSessionTrace, listHistorySessions } from "../api/tauri";
import {
  formatAgentLabel,
  formatHostLabel,
  type AgentKind,
  type EventType,
  type HistoryQuery,
  type PagedSessions,
  type SessionStatus,
  type SessionTrace,
} from "../types/ipc";
import {
  ARCHETYPE_META,
  EVENT_TYPE_META,
  STAGE_META,
  STATUS_META,
  formatDuration,
  formatOffsetFrom,
  formatRepoShort,
  formatShortTime,
  formatSignedDeltaSec,
  formatTimestamp,
  getAgentBadgeStyle,
  getHostBadgeClass,
} from "./format";

export interface HistoryReplayViewProps {
  initialSessionId?: string | null;
  initialRepoId?: string | null;
}

const PAGE_SIZE = 6;

const AGENT_FILTER_OPTIONS: Array<{ value: string; label: string }> = [
  { value: "", label: "全部 Agent" },
  { value: "claude_code", label: "Claude Code" },
  { value: "codex", label: "Codex" },
  { value: "antigravity", label: "Antigravity" },
  { value: "gemini_cli", label: "Gemini CLI" },
  { value: "open_code", label: "OpenCode" },
];

const STATUS_FILTER_OPTIONS: Array<{ value: string; label: string }> = [
  { value: "", label: "全部状态" },
  { value: "done", label: "已完成" },
  { value: "running", label: "执行中" },
  { value: "waiting", label: "待审批" },
  { value: "stalled", label: "疑似卡住" },
  { value: "archived", label: "已归档" },
];

const EVENT_TYPES_ALL: EventType[] = [
  "session_start",
  "prompt_submit",
  "plan_update",
  "tool_start",
  "tool_end",
  "tool_fail",
  "permission_request",
  "notification",
  "assistant_text",
  "turn_stop",
  "subagent_stop",
  "session_end",
];

const PLAN_STATUS_STYLE: Record<string, { label: string; cls: string }> = {
  completed: {
    label: "已完成",
    cls: "bg-emerald-500/15 text-emerald-300 border-emerald-400/30",
  },
  in_progress: {
    label: "进行中",
    cls: "bg-sky-500/15 text-sky-300 border-sky-400/30",
  },
  pending: {
    label: "待执行",
    cls: "bg-slate-500/15 text-slate-300 border-slate-400/25",
  },
  skipped: {
    label: "已跳过",
    cls: "bg-slate-600/20 text-slate-400 border-slate-500/25",
  },
  failed: {
    label: "失败",
    cls: "bg-rose-500/15 text-rose-300 border-rose-400/30",
  },
};

export function HistoryReplayView({
  initialSessionId = null,
  initialRepoId = null,
}: HistoryReplayViewProps) {
  const [search, setSearch] = useState("");
  const [agentFilter, setAgentFilter] = useState("");
  const [statusFilter, setStatusFilter] = useState("");
  const [repoFilter, setRepoFilter] = useState(initialRepoId ?? "");
  const [page, setPage] = useState(1);

  const [paged, setPaged] = useState<PagedSessions | null>(null);
  const [listLoading, setListLoading] = useState(true);
  const [listError, setListError] = useState<string | null>(null);

  const [selectedSessionId, setSelectedSessionId] = useState<string | null>(
    initialSessionId,
  );
  const [trace, setTrace] = useState<SessionTrace | null>(null);
  const [traceLoading, setTraceLoading] = useState(false);
  const [traceError, setTraceError] = useState<string | null>(null);

  const [expandedTurnIds, setExpandedTurnIds] = useState<Record<string, boolean>>({});
  const [eventTypeFilter, setEventTypeFilter] = useState<EventType | "all">("all");
  const [expandedPayloadIds, setExpandedPayloadIds] = useState<Record<string, boolean>>({});

  useEffect(() => {
    if (initialSessionId) {
      setSelectedSessionId(initialSessionId);
    }
  }, [initialSessionId]);

  useEffect(() => {
    if (initialRepoId !== undefined && initialRepoId !== null) {
      setRepoFilter(initialRepoId);
      setPage(1);
    }
  }, [initialRepoId]);

  // Fetch paginated archived sessions
  useEffect(() => {
    let active = true;
    setListLoading(true);
    setListError(null);

    const query: HistoryQuery = {
      search: search.trim() || null,
      agent: (agentFilter || null) as AgentKind | null,
      status: (statusFilter || null) as SessionStatus | null,
      repo_id: repoFilter.trim() || null,
      page,
      page_size: PAGE_SIZE,
    };

    void listHistorySessions(query)
      .then((res) => {
        if (!active) return;
        setPaged(res);
        setListLoading(false);
        setSelectedSessionId((current) => {
          if (current === initialSessionId && current && !query.search && !query.agent &&
              !query.status && !query.repo_id && page === 1) return current;
          if (res.items.some(item => item.session_id === current)) return current;
          return res.items[0]?.session_id ?? null;
        });
      })
      .catch((err) => {
        if (!active) return;
        setListError(err instanceof Error ? err.message : "加载历史会话列表失败");
        setListLoading(false);
      });

    return () => {
      active = false;
    };
  }, [search, agentFilter, statusFilter, repoFilter, page, initialSessionId]);

  // Fetch full trace when a session is selected
  useEffect(() => {
    setTrace(null);
    setTraceError(null);
    if (!selectedSessionId) {
      setTraceLoading(false);
      return;
    }

    let active = true;
    setTraceLoading(true);

    void getSessionTrace(selectedSessionId)
      .then((data) => {
        if (!active) return;
        setTrace(data);
        setTraceLoading(false);
        setEventTypeFilter("all");
        setExpandedPayloadIds({});
        // Expand the first turn by default for instant readability
        const defaults: Record<string, boolean> = {};
        if (data.turns[0]) {
          defaults[data.turns[0].turn_id] = true;
        }
        setExpandedTurnIds(defaults);
      })
      .catch((err) => {
        if (!active) return;
        setTraceError(err instanceof Error ? err.message : "加载会话轨迹失败");
        setTraceLoading(false);
      });

    return () => {
      active = false;
    };
  }, [selectedSessionId]);

  const totalPages = useMemo(() => {
    if (!paged || paged.total === 0) return 1;
    return Math.max(1, Math.ceil(paged.total / paged.page_size));
  }, [paged]);

  const filteredEvents = useMemo(() => {
    const events = trace?.events ?? [];
    if (eventTypeFilter === "all") return events;
    return events.filter((ev) => ev.event_type === eventTypeFilter);
  }, [trace, eventTypeFilter]);

  const availableEventTypes = useMemo(() => {
    const set = new Set<EventType>();
    for (const ev of trace?.events ?? []) {
      set.add(ev.event_type);
    }
    return EVENT_TYPES_ALL.filter((et) => set.has(et));
  }, [trace]);

  const totalStageSpanDuration = useMemo(() => {
    const spans = trace?.stage_spans ?? [];
    return Math.max(
      1,
      spans.reduce((acc, s) => acc + Math.max(1000, s.duration_ms ?? 1000), 0),
    );
  }, [trace]);

  const toggleTurn = (turnId: string) => {
    setExpandedTurnIds((prev) => ({ ...prev, [turnId]: !prev[turnId] }));
  };

  const togglePayload = (eventId: string) => {
    setExpandedPayloadIds((prev) => ({ ...prev, [eventId]: !prev[eventId] }));
  };

  return (
    <div className="grid grid-cols-1 gap-6 lg:grid-cols-12">
      {/* Left Column: Searchable, filterable, paginated session list */}
      <aside className="flex flex-col rounded-2xl border border-abyss-700/80 bg-abyss-900/80 shadow-lg lg:col-span-4 xl:col-span-4">
        <div className="space-y-3 border-b border-abyss-800 p-4">
          <div className="flex items-center justify-between">
            <h2 className="flex items-center gap-2 text-sm font-semibold text-slate-100">
              <History className="h-4 w-4 text-whale-exploring" />
              本地归档会话
            </h2>
            <span className="rounded-full border border-abyss-700 bg-abyss-950 px-2 py-0.5 font-mono text-[11px] text-slate-400">
              共 {paged?.total ?? 0} 条
            </span>
          </div>

          <div className="relative">
            <Search className="pointer-events-none absolute top-1/2 left-3 h-3.5 w-3.5 -translate-y-1/2 text-slate-400" />
            <input
              type="search"
              aria-label="搜索历史会话"
              value={search}
              onChange={(e) => {
                setSearch(e.target.value);
                setPage(1);
              }}
              placeholder="搜索标题、分支、仓库或模型…"
              className="w-full rounded-xl border border-abyss-700 bg-abyss-950 py-2 pr-3 pl-9 text-xs text-slate-100 placeholder:text-slate-500 outline-none transition focus:border-whale-coding"
            />
          </div>

          <div className="grid grid-cols-2 gap-2">
            <select
              aria-label="历史列表按 Agent 筛选"
              value={agentFilter}
              onChange={(e) => {
                setAgentFilter(e.target.value);
                setPage(1);
              }}
              className="rounded-lg border border-abyss-700 bg-abyss-950 px-2.5 py-1.5 text-xs text-slate-200 outline-none focus:border-whale-coding"
            >
              {AGENT_FILTER_OPTIONS.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {opt.label}
                </option>
              ))}
            </select>

            <select
              aria-label="历史列表按状态筛选"
              value={statusFilter}
              onChange={(e) => {
                setStatusFilter(e.target.value);
                setPage(1);
              }}
              className="rounded-lg border border-abyss-700 bg-abyss-950 px-2.5 py-1.5 text-xs text-slate-200 outline-none focus:border-whale-coding"
            >
              {STATUS_FILTER_OPTIONS.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {opt.label}
                </option>
              ))}
            </select>
          </div>

          {repoFilter && (
            <div className="flex items-center justify-between rounded-lg border border-sky-400/30 bg-sky-500/10 px-2.5 py-1 text-[11px] text-sky-200">
              <span className="truncate">仓库过滤：{formatRepoShort(repoFilter)}</span>
              <button
                type="button"
                onClick={() => {
                  setRepoFilter("");
                  setPage(1);
                }}
                className="ml-2 shrink-0 text-sky-300 hover:text-sky-100"
              >
                清除
              </button>
            </div>
          )}
        </div>

        {/* Session Items List */}
        <div className="deepdeep-scroll flex-1 space-y-2 overflow-y-auto p-3">
          {listError && (
            <div
              role="alert"
              className="rounded-xl border border-rose-400/30 bg-rose-500/10 p-3 text-xs text-rose-200"
            >
              {listError}
            </div>
          )}

          {listLoading && !paged ? (
            <div className="py-10 text-center text-xs text-slate-400">
              正在读取本地归档…
            </div>
          ) : (paged?.items.length ?? 0) === 0 ? (
            <div className="rounded-xl border border-dashed border-abyss-700 py-10 text-center text-xs text-slate-400">
              没有匹配的历史会话
            </div>
          ) : (
            paged?.items.map((item) => {
              const selected = item.session_id === selectedSessionId;
              const agentStyle = getAgentBadgeStyle(item.agent);
              const statusMeta = STATUS_META[item.status] ?? STATUS_META.done;

              return (
                <button
                  key={item.session_id}
                  type="button"
                  onClick={() => setSelectedSessionId(item.session_id)}
                  aria-current={selected ? "true" : undefined}
                  data-testid={`session-item-${item.session_id}`}
                  className={`w-full rounded-xl border p-3 text-left transition ${
                    selected
                      ? "border-whale-coding/60 bg-abyss-800/90 shadow-md ring-1 ring-whale-coding/30"
                      : "border-abyss-800 bg-abyss-950/60 hover:border-abyss-600 hover:bg-abyss-850/70"
                  }`}
                >
                  <div className="flex flex-wrap items-center justify-between gap-1.5">
                    <div className="flex items-center gap-1.5">
                      <span
                        className={`inline-flex items-center rounded-md border px-1.5 py-0.5 font-mono text-[10px] font-semibold ${agentStyle.badgeClass}`}
                        title={formatAgentLabel(item.agent)}
                      >
                        {agentStyle.short}
                      </span>
                      <span
                        className={`inline-flex items-center rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${getHostBadgeClass(item.host_app)}`}
                      >
                        {formatHostLabel(item.host_app)}
                      </span>
                    </div>

                    <span
                      className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[10px] font-medium ${statusMeta.badgeClass}`}
                    >
                      <span
                        className={`h-1.5 w-1.5 rounded-full ${statusMeta.dotClass}`}
                      />
                      {statusMeta.label}
                    </span>
                  </div>

                  <p className="mt-2 line-clamp-2 text-xs font-medium text-slate-100">
                    {item.title}
                  </p>

                  <div className="mt-2 flex flex-wrap items-center gap-x-2.5 gap-y-1 text-[11px] text-slate-400">
                    <span className="truncate max-w-[160px]" title={item.repo_id ?? ""}>
                      {formatRepoShort(item.repo_id)}
                    </span>
                    {item.branch && (
                      <span className="inline-flex items-center gap-1 font-mono text-[10px] text-sky-300/90">
                        <GitBranch className="h-3 w-3" />
                        {item.branch}
                      </span>
                    )}
                  </div>

                  <div className="mt-2 flex items-center justify-between border-t border-abyss-800/80 pt-2 text-[11px] text-slate-400">
                    <span className="inline-flex items-center gap-1 font-mono text-slate-300">
                      <Clock className="h-3 w-3 text-slate-400" />
                      {formatDuration(item.duration_ms)}
                    </span>
                    <div className="flex items-center gap-2">
                      {item.retry_rounds > 0 && (
                        <span className="rounded bg-rose-500/15 px-1.5 py-0.5 font-mono text-[10px] text-rose-300">
                          重试 {item.retry_rounds}
                        </span>
                      )}
                      {item.is_backfilled && (
                        <span className="rounded bg-abyss-800 px-1.5 py-0.5 text-[10px] text-slate-400">
                          历史回溯
                        </span>
                      )}
                      <span className="font-mono text-[10px]">
                        {formatShortTime(item.started_at_ms)}
                      </span>
                    </div>
                  </div>
                </button>
              );
            })
          )}
        </div>

        {/* Pagination Bar */}
        <div className="flex items-center justify-between border-t border-abyss-800 px-4 py-2.5 text-xs text-slate-400">
          <button
            type="button"
            disabled={page <= 1}
            onClick={() => setPage((p) => Math.max(1, p - 1))}
            className="inline-flex items-center gap-1 rounded-lg border border-abyss-700 bg-abyss-950 px-2.5 py-1 text-slate-200 transition hover:bg-abyss-850 disabled:cursor-not-allowed disabled:opacity-40"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
            上一页
          </button>
          <span className="font-mono text-[11px]">
            第 {page} / {totalPages} 页
          </span>
          <button
            type="button"
            disabled={page >= totalPages}
            onClick={() => setPage((p) => Math.min(totalPages, p + 1))}
            className="inline-flex items-center gap-1 rounded-lg border border-abyss-700 bg-abyss-950 px-2.5 py-1 text-slate-200 transition hover:bg-abyss-850 disabled:cursor-not-allowed disabled:opacity-40"
          >
            下一页
            <ChevronRight className="h-3.5 w-3.5" />
          </button>
        </div>
      </aside>

      {/* Right Column: Full Chronological Trace Replay */}
      <section
        aria-label="会话轨迹复盘详情"
        className="space-y-5 lg:col-span-8 xl:col-span-8"
      >
        {traceError && (
          <div
            role="alert"
            className="rounded-2xl border border-rose-400/35 bg-rose-500/10 p-4 text-xs text-rose-200"
          >
            {traceError}
          </div>
        )}

        {traceLoading && !trace ? (
          <div className="flex h-64 items-center justify-center rounded-2xl border border-abyss-700/80 bg-abyss-900/80 text-xs text-slate-400">
            正在载入完整会话轨迹…
          </div>
        ) : !trace ? (
          <div className="flex h-64 flex-col items-center justify-center gap-2 rounded-2xl border border-dashed border-abyss-700 bg-abyss-900/50 text-xs text-slate-400">
            <Database className="h-6 w-6 text-abyss-600" />
            <p>选择会话，查看执行过程与预测偏差</p>
          </div>
        ) : (
          <>
            {/* Trace Header Card */}
            <div className="rounded-2xl border border-abyss-700/80 bg-abyss-900/85 p-5 shadow-lg">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="space-y-1.5">
                  <div className="flex flex-wrap items-center gap-2">
                    <span
                      className={`inline-flex items-center rounded-md border px-2 py-0.5 text-[11px] font-medium ${getAgentBadgeStyle(trace.session.agent).badgeClass}`}
                    >
                      {formatAgentLabel(trace.session.agent)}
                    </span>
                    <span
                      className={`inline-flex items-center rounded-md border px-2 py-0.5 text-[11px] font-medium ${getHostBadgeClass(trace.session.host_app)}`}
                    >
                      {formatHostLabel(trace.session.host_app)}
                    </span>
                    {trace.session.model && (
                      <span className="rounded-md border border-abyss-700 bg-abyss-950 px-2 py-0.5 font-mono text-[11px] text-slate-300">
                        {trace.session.model}
                      </span>
                    )}
                    <span
                      className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[11px] font-medium ${
                        (STATUS_META[trace.session.status] ?? STATUS_META.done)
                          .badgeClass
                      }`}
                    >
                      {(STATUS_META[trace.session.status] ?? STATUS_META.done).label}
                    </span>
                  </div>

                  <h3
                    data-testid="trace-session-title"
                    className="text-base font-semibold text-slate-50"
                  >
                    {trace.session.title}
                  </h3>

                  <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-slate-400">
                    <span className="font-mono text-slate-300">
                      {formatRepoShort(trace.session.repo_id)}
                    </span>
                    {trace.session.branch && (
                      <span className="inline-flex items-center gap-1 font-mono text-sky-300">
                        <GitBranch className="h-3.5 w-3.5" />
                        {trace.session.branch}
                      </span>
                    )}
                    <span className="font-mono text-[11px]">
                      ID: {trace.session.session_id}
                    </span>
                  </div>
                </div>

                <div className="rounded-xl border border-abyss-700 bg-abyss-950/80 px-3.5 py-2 text-right">
                  <div className="text-[11px] text-slate-400">总执行耗时</div>
                  <div className="font-mono text-lg font-semibold text-whale-coding">
                    {formatDuration(trace.session.duration_ms)}
                  </div>
                  <div className="font-mono text-[10px] text-slate-500">
                    {formatTimestamp(trace.session.started_at_ms)}
                  </div>
                </div>
              </div>
            </div>

            {/* 1. Turns Accordion */}
            <div className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg">
              <h4 className="flex items-center gap-2 text-sm font-semibold text-slate-100">
                <ListChecks className="h-4 w-4 text-whale-planning" />
                轮次拆解（Turns · {trace.turns.length}）
              </h4>

              <div className="mt-3 space-y-2.5">
                {trace.turns.map((turn) => {
                  const expanded = Boolean(expandedTurnIds[turn.turn_id]);
                  const archetype =
                    ARCHETYPE_META[turn.archetype] ?? ARCHETYPE_META.unknown;

                  return (
                    <div
                      key={turn.turn_id}
                      className="overflow-hidden rounded-xl border border-abyss-700/70 bg-abyss-950/70"
                    >
                      <button
                        type="button"
                        aria-expanded={expanded}
                        onClick={() => toggleTurn(turn.turn_id)}
                        className="flex w-full items-center justify-between gap-3 px-4 py-3 text-left transition hover:bg-abyss-850/60"
                      >
                        <div className="min-w-0 flex-1 space-y-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="font-mono text-xs font-semibold text-sky-300">
                              Turn #{turn.turn_index}
                            </span>
                            <span
                              className={`rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${archetype.badgeClass}`}
                            >
                              {archetype.label}
                            </span>
                            <span className="rounded-md border border-abyss-700 bg-abyss-900 px-1.5 py-0.5 text-[10px] text-slate-300">
                              {turn.plan_mode === "explicit"
                                ? "显式计划模式"
                                : "隐式阶段模式"}
                            </span>
                            {turn.retry_rounds > 0 && (
                              <span className="inline-flex items-center gap-1 rounded-md border border-rose-400/30 bg-rose-500/15 px-1.5 py-0.5 text-[10px] font-medium text-rose-300">
                                <AlertTriangle className="h-3 w-3" />
                                重试 {turn.retry_rounds} 轮
                              </span>
                            )}
                          </div>
                          <p className="truncate text-xs text-slate-200">
                            {turn.prompt_summary || "（无摘要指令）"}
                          </p>
                        </div>

                        <div className="flex shrink-0 items-center gap-3">
                          <span className="font-mono text-xs text-slate-300">
                            {formatDuration(turn.duration_ms)}
                          </span>
                          <ChevronDown
                            className={`h-4 w-4 text-slate-400 transition-transform ${
                              expanded ? "rotate-180" : ""
                            }`}
                          />
                        </div>
                      </button>

                      {expanded && (
                        <div className="space-y-3 border-t border-abyss-800 px-4 py-3 text-xs">
                          <div className="flex flex-wrap items-center gap-4 text-[11px] text-slate-400">
                            <span>
                              复杂度系数：
                              <strong className="font-mono text-slate-200">
                                {turn.complexity_factor.toFixed(2)}x
                              </strong>
                            </span>
                            <span>
                              结果：
                              <strong className="text-emerald-300">
                                {turn.outcome ?? "completed"}
                              </strong>
                            </span>
                            <span>
                              开始：{formatTimestamp(turn.started_at_ms)}
                            </span>
                          </div>

                          {turn.plan_items.length > 0 && (
                            <div className="space-y-1.5">
                              <div className="text-[11px] font-medium text-slate-400">
                                显式计划步骤（{turn.plan_items.length}）
                              </div>
                              <ol className="space-y-1.5">
                                {turn.plan_items.map((step, idx) => {
                                  const st =
                                    PLAN_STATUS_STYLE[step.status] ??
                                    PLAN_STATUS_STYLE.pending;
                                  return (
                                    <li
                                      key={step.id}
                                      className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-abyss-800 bg-abyss-900/70 px-3 py-1.5"
                                    >
                                      <div className="flex items-center gap-2">
                                        <span className="font-mono text-[11px] text-slate-500">
                                          {idx + 1}.
                                        </span>
                                        <span className="text-slate-200">
                                          {step.label}
                                        </span>
                                        {step.is_added_dynamically && (
                                          <span className="rounded bg-amber-500/15 px-1.5 py-0.5 text-[10px] text-amber-300">
                                            动态新增
                                          </span>
                                        )}
                                      </div>
                                      <div className="flex items-center gap-2">
                                        {step.elapsed_ms !== undefined &&
                                          step.elapsed_ms !== null && (
                                            <span className="font-mono text-[11px] text-slate-400">
                                              {formatDuration(step.elapsed_ms)}
                                            </span>
                                          )}
                                        <span
                                          className={`rounded border px-1.5 py-0.5 text-[10px] ${st.cls}`}
                                        >
                                          {st.label}
                                        </span>
                                      </div>
                                    </li>
                                  );
                                })}
                              </ol>
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            </div>

            {/* 2. Stage Spans Timeline Bar */}
            <div className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg">
              <div className="flex items-center justify-between gap-2">
                <h4 className="flex items-center gap-2 text-sm font-semibold text-slate-100">
                  <Sparkles className="h-4 w-4 text-whale-coding" />
                  阶段时间轴（Stage Spans · {trace.stage_spans.length}）
                </h4>
                <span className="text-[11px] text-slate-400">
                  各阶段耗时比例、工具调用与失败计数
                </span>
              </div>

              {trace.stage_spans.length === 0 ? (
                <p className="mt-3 text-xs text-slate-400">暂无阶段耗时分段</p>
              ) : (
                <>
                  {/* Proportional horizontal timeline bar */}
                  <div
                    role="img"
                    aria-label="阶段时间轴比例条"
                    className="mt-3 flex h-6 w-full overflow-hidden rounded-xl bg-abyss-950 p-1 ring-1 ring-abyss-700"
                  >
                    {trace.stage_spans.map((span) => {
                      const meta = STAGE_META[span.stage_kind] ?? STAGE_META.coding;
                      const widthPct =
                        (Math.max(1000, span.duration_ms ?? 1000) /
                          totalStageSpanDuration) *
                        100;
                      return (
                        <div
                          key={span.span_id}
                          style={{
                            width: `${widthPct}%`,
                            backgroundColor: meta.hex,
                          }}
                          title={`${span.stage_label} · ${formatDuration(span.duration_ms)} · 工具 ${span.tool_count} 次 · 失败 ${span.fail_count} 次`}
                          className="mx-0.5 flex h-full items-center justify-center overflow-hidden rounded-md px-1 text-[10px] font-semibold text-abyss-950 first:ml-0 last:mr-0"
                        >
                          {widthPct >= 14 ? span.stage_label : ""}
                        </div>
                      );
                    })}
                  </div>

                  {/* Detailed stage span chips */}
                  <div className="mt-3 grid grid-cols-1 gap-2 sm:grid-cols-2">
                    {trace.stage_spans.map((span) => {
                      const meta = STAGE_META[span.stage_kind] ?? STAGE_META.coding;
                      return (
                        <div
                          key={span.span_id}
                          className="flex items-center justify-between gap-2 rounded-xl border border-abyss-800 bg-abyss-950/60 px-3 py-2 text-xs"
                        >
                          <div className="flex min-w-0 items-center gap-2">
                            <span
                              className="h-2.5 w-2.5 shrink-0 rounded-full"
                              style={{ backgroundColor: meta.hex }}
                            />
                            <span className="truncate font-medium text-slate-100">
                              {span.stage_label}
                            </span>
                            {span.retry_round > 0 && (
                              <span className="rounded bg-rose-500/15 px-1.5 py-0.5 font-mono text-[10px] text-rose-300">
                                R{span.retry_round}
                              </span>
                            )}
                          </div>
                          <div className="flex shrink-0 items-center gap-2.5 font-mono text-[11px]">
                            <span className="text-slate-200">
                              {formatDuration(span.duration_ms)}
                            </span>
                            <span className="inline-flex items-center gap-1 text-slate-400">
                              <Wrench className="h-3 w-3" />
                              {span.tool_count}
                            </span>
                            <span
                              className={
                                span.fail_count > 0
                                  ? "font-semibold text-rose-300"
                                  : "text-slate-500"
                              }
                            >
                              失败 {span.fail_count}
                            </span>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </>
              )}
            </div>

            {/* 3. Prediction Snapshots Comparison */}
            <div className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg">
              <h4 className="flex items-center gap-2 text-sm font-semibold text-slate-100">
                <Target className="h-4 w-4 text-whale-verifying" />
                预测快照对比（Prediction Snapshots · {trace.predictions.length}）
              </h4>
              <p className="mt-0.5 text-xs text-slate-400">
                对比当时给出的 P50 / P80 预估剩余耗时与任务完成后的真实剩余时间及误差
              </p>

              {trace.predictions.length === 0 ? (
                <p className="mt-3 text-xs text-slate-400">
                  本次会话暂无记录的预测快照
                </p>
              ) : (
                <div className="mt-3 overflow-x-auto">
                  <table className="w-full min-w-[600px] border-collapse text-left text-xs">
                    <thead>
                      <tr className="border-b border-abyss-700/80 text-[11px] text-slate-400">
                        <th className="py-2 pr-3 font-medium">作用域 / 层级</th>
                        <th className="py-2 pr-3 font-medium">预测 P50 / P80</th>
                        <th className="py-2 pr-3 font-medium">真实剩余</th>
                        <th className="py-2 pr-3 font-medium">误差 (实-P50)</th>
                        <th className="py-2 pr-3 font-medium">P80 命中</th>
                        <th className="py-2 font-medium">预测依据</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-abyss-800/80">
                      {trace.predictions.map((snap) => {
                        const actual = snap.actual_remaining_ms;
                        const delta =
                          actual !== null && actual !== undefined
                            ? actual - snap.pred_p50_ms
                            : null;
                        const hitP80 =
                          actual !== null && actual !== undefined
                            ? actual <= snap.pred_p80_ms
                            : null;

                        return (
                          <tr key={snap.snapshot_id} className="align-top">
                            <td className="py-2.5 pr-3">
                              <div className="flex items-center gap-1.5">
                                <span className="rounded bg-abyss-800 px-1.5 py-0.5 font-mono text-[10px] text-sky-200">
                                  {snap.scope === "turn" ? "本轮" : "阶段"}
                                </span>
                                <span className="rounded border border-sky-400/30 bg-sky-500/10 px-1.5 py-0.5 font-mono text-[10px] text-sky-300">
                                  {snap.bucket_level}
                                </span>
                              </div>
                              <div className="mt-1 font-mono text-[10px] text-slate-500">
                                已运行 {formatDuration(snap.elapsed_ms)}
                              </div>
                            </td>
                            <td className="py-2.5 pr-3 font-mono">
                              <div className="text-slate-100">
                                P50 {formatDuration(snap.pred_p50_ms)}
                              </div>
                              <div className="text-[11px] text-slate-400">
                                P80 {formatDuration(snap.pred_p80_ms)}
                              </div>
                            </td>
                            <td className="py-2.5 pr-3 font-mono text-slate-100">
                              {actual !== null && actual !== undefined
                                ? formatDuration(actual)
                                : "未回填"}
                            </td>
                            <td className="py-2.5 pr-3 font-mono">
                              {delta !== null ? (
                                <span
                                  className={
                                    Math.abs(delta) <= 15_000
                                      ? "text-emerald-300"
                                      : "text-amber-300"
                                  }
                                >
                                  {formatSignedDeltaSec(delta)}
                                </span>
                              ) : (
                                "—"
                              )}
                            </td>
                            <td className="py-2.5 pr-3">
                              {hitP80 === null ? (
                                <span className="text-slate-500">—</span>
                              ) : hitP80 ? (
                                <span className="inline-flex items-center gap-1 rounded-full border border-emerald-400/30 bg-emerald-500/15 px-2 py-0.5 text-[10px] text-emerald-300">
                                  <CheckCircle2 className="h-3 w-3" />
                                  命中
                                </span>
                              ) : (
                                <span className="inline-flex items-center gap-1 rounded-full border border-rose-400/30 bg-rose-500/15 px-2 py-0.5 text-[10px] text-rose-300">
                                  超出 P80
                                </span>
                              )}
                            </td>
                            <td className="py-2.5 text-slate-300">
                              {snap.reason_text}
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              )}
            </div>

            {/* 4. Complete Local Event Trajectory Log */}
            <div className="rounded-2xl border border-abyss-700/80 bg-abyss-900/80 p-5 shadow-lg">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div>
                  <h4 className="flex items-center gap-2 text-sm font-semibold text-slate-100">
                    <Terminal className="h-4 w-4 text-whale-exploring" />
                    完整本地事件轨迹（Events · {filteredEvents.length}/
                    {trace.events.length}）
                  </h4>
                  <p className="mt-0.5 text-xs text-slate-400">
                    所有事件载荷已在落盘前经过本地正则秘钥脱敏（[REDACTED]）
                  </p>
                </div>

                <select
                  aria-label="按事件类型筛选轨迹"
                  value={eventTypeFilter}
                  onChange={(e) =>
                    setEventTypeFilter(e.target.value as EventType | "all")
                  }
                  className="rounded-lg border border-abyss-700 bg-abyss-950 px-3 py-1.5 text-xs text-slate-200 outline-none focus:border-whale-coding"
                >
                  <option value="all">全部事件类型</option>
                  {availableEventTypes.map((et) => (
                    <option key={et} value={et}>
                      {EVENT_TYPE_META[et]?.label ?? et} ({et})
                    </option>
                  ))}
                </select>
              </div>

              <div className="mt-4 space-y-2">
                {filteredEvents.length === 0 ? (
                  <div className="rounded-xl border border-dashed border-abyss-700 py-8 text-center text-xs text-slate-400">
                    该事件类型下无记录
                  </div>
                ) : (
                  filteredEvents.map((ev) => {
                    const meta = EVENT_TYPE_META[ev.event_type] ?? {
                      label: ev.event_type,
                      badgeClass: "bg-slate-600/20 text-slate-300 border-slate-500/30",
                    };
                    const payloadOpen = Boolean(expandedPayloadIds[ev.event_id]);

                    return (
                      <div
                        key={ev.event_id}
                        className="rounded-xl border border-abyss-800 bg-abyss-950/65 p-3 text-xs"
                      >
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="flex flex-wrap items-center gap-2">
                            <span
                              className="font-mono text-[11px] text-slate-400"
                              title={formatTimestamp(ev.timestamp_ms)}
                            >
                              {formatOffsetFrom(
                                trace.session.started_at_ms,
                                ev.timestamp_ms,
                              )}
                            </span>
                            <span
                              className={`rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${meta.badgeClass}`}
                            >
                              {meta.label}
                            </span>
                            <span className="rounded bg-abyss-800 px-1.5 py-0.5 font-mono text-[10px] text-slate-400">
                              {ev.ingest_channel}
                            </span>
                            {ev.raw_tool && (
                              <span className="rounded border border-abyss-700 bg-abyss-900 px-1.5 py-0.5 font-mono text-[10px] text-cyan-200">
                                {ev.raw_tool}
                              </span>
                            )}
                            {ev.command_sig && (
                              <code className="rounded border border-sky-400/25 bg-sky-500/10 px-1.5 py-0.5 font-mono text-[10px] text-sky-200">
                                $ {ev.command_sig}
                              </code>
                            )}
                          </div>

                          <div className="flex items-center gap-2.5">
                            {ev.duration_ms !== null &&
                              ev.duration_ms !== undefined && (
                                <span className="font-mono text-[11px] text-slate-400">
                                  {formatDuration(ev.duration_ms)}
                                </span>
                              )}
                            <button
                              type="button"
                              aria-expanded={payloadOpen}
                              onClick={() => togglePayload(ev.event_id)}
                              className="inline-flex items-center gap-1 rounded-md border border-abyss-700 bg-abyss-900 px-2 py-0.5 text-[10px] text-slate-300 transition hover:border-sky-400/40 hover:text-sky-200"
                            >
                              <Code2 className="h-3 w-3" />
                              {payloadOpen ? "收起载荷" : "脱敏 JSON"}
                            </button>
                          </div>
                        </div>

                        <p className="mt-2 text-slate-200">{ev.summary}</p>

                        {payloadOpen && (
                          <pre className="deepdeep-scroll mt-2.5 max-h-48 overflow-auto rounded-lg border border-abyss-800 bg-abyss-950 p-2.5 font-mono text-[11px] text-sky-200/90">
                            {JSON.stringify(ev.payload_json, null, 2)}
                          </pre>
                        )}
                      </div>
                    );
                  })
                )}
              </div>
            </div>
          </>
        )}
      </section>
    </div>
  );
}

export default HistoryReplayView;
