import { useEffect, useState } from "react";
import {
  ArrowLeft,
  BarChart3,
  History,
  Loader2,
  Settings,
  ShieldCheck,
  Waves,
} from "lucide-react";
import { onBackfillProgress } from "../api/tauri";
import { formatAgentLabel, type BackfillProgress } from "../types/ipc";
import { AnalyticsView } from "./AnalyticsView";
import { HistoryReplayView } from "./HistoryReplayView";
import { SettingsView } from "./SettingsView";

export type DashboardTab = "analytics" | "history" | "settings";

export interface DashboardAppProps {
  initialTab?: DashboardTab;
  initialSessionId?: string | null;
  embedded?: boolean;
  onBackToPreview?: () => void;
}

interface NavItem {
  id: DashboardTab;
  label: string;
  subtitle: string;
  icon: typeof BarChart3;
}

const NAV_ITEMS: NavItem[] = [
  {
    id: "analytics",
    label: "统计分析",
    subtitle: "阶段耗时拆解、最慢命令瓶颈与 ETA 预测准确度复盘",
    icon: BarChart3,
  },
  {
    id: "history",
    label: "历史复盘",
    subtitle: "检索本地 SQLite 完整归档，按时间轴回放决策与预测偏差",
    icon: History,
  },
  {
    id: "settings",
    label: "设置与集成",
    subtitle: "一键 Hooks 安装、皮肤包热切、提醒音效与本地隐私归档",
    icon: Settings,
  },
];

export function DashboardApp({
  initialTab = "analytics",
  initialSessionId = null,
  embedded = false,
  onBackToPreview,
}: DashboardAppProps) {
  const [activeTab, setActiveTab] = useState<DashboardTab>(initialTab);
  const [historySessionId, setHistorySessionId] = useState<string | null>(
    initialSessionId,
  );
  const [historyRepoFilter, setHistoryRepoFilter] = useState<string | null>(
    null,
  );
  const [backfill, setBackfill] = useState<BackfillProgress | null>(null);
  const [backfillDismissed, setBackfillDismissed] = useState(false);

  useEffect(() => {
    setActiveTab(initialTab);
  }, [initialTab]);

  useEffect(() => {
    if (initialSessionId) {
      setHistorySessionId(initialSessionId);
    }
  }, [initialSessionId]);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;

    void onBackfillProgress((progress) => {
      if (!active) return;
      setBackfill(progress);
      if (progress.in_progress) {
        setBackfillDismissed(false);
      }
    }).then((fn) => {
      if (active) {
        unlisten = fn;
      } else {
        fn();
      }
    });

    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  const currentNav =
    NAV_ITEMS.find((item) => item.id === activeTab) ?? NAV_ITEMS[0];

  const backfillPct =
    backfill && backfill.total_files > 0
      ? Math.min(
          100,
          Math.round((backfill.scanned_files / backfill.total_files) * 100),
        )
      : 0;

  return (
    <div
      className={`flex w-full bg-abyss-950 text-slate-100 ${
        embedded ? "min-h-[calc(100vh-3.25rem)]" : "min-h-screen"
      }`}
    >
      {/* Left Sidebar Navigation */}
      <aside className="hidden w-60 shrink-0 flex-col justify-between border-r border-abyss-800/90 bg-abyss-900/90 p-4 md:flex">
        <div>
          <div className="flex items-center gap-2.5 px-2 py-2">
            <div className="flex h-9 w-9 items-center justify-center rounded-xl border border-sky-400/35 bg-gradient-to-br from-sky-500/25 to-indigo-500/25 text-whale-coding shadow-inner">
              <Waves className="h-5 w-5" />
            </div>
            <div>
              <div className="text-sm font-semibold tracking-tight text-slate-50">
                DeepDeep
              </div>
              <div className="text-[11px] text-sky-300/80">
                深潜进度分析看板
              </div>
            </div>
          </div>

          <nav
            aria-label="看板导航"
            className="mt-6 space-y-1.5"
          >
            {NAV_ITEMS.map((item) => {
              const Icon = item.icon;
              const isCurrent = activeTab === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  aria-current={isCurrent ? "page" : undefined}
                  onClick={() => setActiveTab(item.id)}
                  className={`flex w-full items-center gap-3 rounded-xl px-3 py-2.5 text-left text-xs font-medium transition ${
                    isCurrent
                      ? "border border-sky-400/35 bg-sky-500/15 text-sky-100 shadow-sm"
                      : "border border-transparent text-slate-400 hover:bg-abyss-850 hover:text-slate-200"
                  }`}
                >
                  <Icon
                    className={`h-4 w-4 ${
                      isCurrent ? "text-whale-coding" : "text-slate-400"
                    }`}
                  />
                  <span>{item.label}</span>
                </button>
              );
            })}
          </nav>
        </div>

        <div className="space-y-2.5">
          {embedded && onBackToPreview && (
            <button
              type="button"
              onClick={onBackToPreview}
              className="flex w-full items-center justify-center gap-2 rounded-xl border border-abyss-700 bg-abyss-950 px-3 py-2 text-xs font-medium text-sky-200 transition hover:border-sky-400/40 hover:bg-abyss-850"
            >
              <ArrowLeft className="h-3.5 w-3.5" />
              返回悬浮桌面预览
            </button>
          )}
          <div className="rounded-xl border border-emerald-400/20 bg-emerald-950/20 p-3 text-[11px] text-slate-300">
            <div className="flex items-center gap-1.5 font-medium text-emerald-300">
              <ShieldCheck className="h-3.5 w-3.5" />
              纯本地零遥测
            </div>
            <p className="mt-1 leading-relaxed text-slate-400">
              所有归档与预测基线均存放在本机 SQLite WAL，默认零外网调用。
            </p>
          </div>
        </div>
      </aside>

      {/* Main Content Area */}
      <div className="flex min-w-0 flex-1 flex-col">
        {/* Clean Header (includes mobile tab navigation) */}
        <header className="sticky top-0 z-10 border-b border-abyss-800/90 bg-abyss-950/90 px-5 py-4 backdrop-blur-md">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <h1 className="text-base font-semibold text-slate-50">
                {currentNav.label}
              </h1>
              <p className="mt-0.5 text-xs text-slate-400">
                {currentNav.subtitle}
              </p>
            </div>

            {/* Responsive navigation pills for smaller viewports */}
            <div className="flex items-center gap-1.5 md:hidden">
              {NAV_ITEMS.map((item) => {
                const isCurrent = activeTab === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => setActiveTab(item.id)}
                    className={`rounded-lg px-2.5 py-1.5 text-xs font-medium transition ${
                      isCurrent
                        ? "bg-sky-500/20 text-sky-200 ring-1 ring-sky-400/35"
                        : "bg-abyss-900 text-slate-400"
                    }`}
                  >
                    {item.label}
                  </button>
                );
              })}
            </div>
          </div>

          {/* Live Backfill Progress Banner */}
          {backfill && !backfillDismissed && (
            <div
              role="status"
              data-testid="backfill-banner"
              className="mt-3 rounded-xl border border-sky-400/35 bg-sky-950/40 px-3.5 py-2.5 text-xs text-sky-100"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  {backfill.in_progress && (
                    <Loader2 className="h-3.5 w-3.5 animate-spin text-whale-coding" />
                  )}
                  <span className="font-medium">
                    {backfill.in_progress
                      ? "正在后台冷启动回溯历史 Transcript…"
                      : "历史 Transcript 冷启动回溯已完成"}
                  </span>
                  {backfill.current_agent && backfill.in_progress && (
                    <span className="rounded bg-abyss-900 px-1.5 py-0.5 text-[10px] text-sky-300">
                      {formatAgentLabel(backfill.current_agent)}
                    </span>
                  )}
                </div>

                <div className="flex items-center gap-3 font-mono text-[11px] text-sky-200">
                  <span>
                    文件 {backfill.scanned_files}/{backfill.total_files} ({backfillPct}%)
                  </span>
                  <span>已导入 {backfill.imported_sessions} 会话</span>
                  {!backfill.in_progress && (
                    <button
                      type="button"
                      onClick={() => setBackfillDismissed(true)}
                      className="text-sky-300/80 hover:text-white"
                    >
                      关闭
                    </button>
                  )}
                </div>
              </div>

              {backfill.in_progress && (
                <div className="mt-2 h-1.5 w-full overflow-hidden rounded-full bg-abyss-900">
                  <div
                    className="h-full rounded-full bg-whale-coding transition-all duration-300"
                    style={{ width: `${backfillPct}%` }}
                  />
                </div>
              )}
            </div>
          )}
        </header>

        {/* Active View Content */}
        <main className="deepdeep-scroll flex-1 overflow-y-auto p-5 lg:p-6">
          <div className="mx-auto max-w-7xl">
            {activeTab === "analytics" && (
              <AnalyticsView
                onNavigateHistory={(repoId) => {
                  setHistoryRepoFilter(repoId ?? null);
                  setActiveTab("history");
                }}
              />
            )}
            {activeTab === "history" && (
              <HistoryReplayView
                initialSessionId={historySessionId}
                initialRepoId={historyRepoFilter}
              />
            )}
            {activeTab === "settings" && <SettingsView />}
          </div>
        </main>
      </div>
    </div>
  );
}

export default DashboardApp;
