import { lazy, Suspense, useEffect, useState } from "react";
import {
  ChartNoAxesColumn,
  History,
  LayoutGrid,
  Maximize2,
  PictureInPicture2,
  Settings,
} from "lucide-react";
import { onBackfillProgress } from "../api/tauri";
import { HudApp, type HudAppProps } from "../hud/HudApp";
import { formatAgentLabel, type BackfillProgress } from "../types/ipc";
import { Overview } from "./Overview";
import "./dashboard.css";

const AnalyticsView = lazy(() => import("./AnalyticsView"));
const HistoryReplayView = lazy(() => import("./HistoryReplayView"));
const SettingsView = lazy(() => import("./SettingsView"));

export type DashboardTab = "overview" | "analytics" | "history" | "settings";

interface DashboardAppProps {
  initialTab?: DashboardTab;
  initialSessionId?: string | null;
  embedded?: boolean;
}

const tabs = [
  { id: "overview", label: "任务概览", icon: LayoutGrid },
  { id: "analytics", label: "统计分析", icon: ChartNoAxesColumn },
  { id: "history", label: "历史复盘", icon: History },
] as const;

export function DashboardApp({
  initialTab = "analytics",
  initialSessionId = null,
  embedded = false,
}: DashboardAppProps) {
  const [activeTab, setActiveTab] = useState(initialTab);
  const [session, setSession] = useState(initialSessionId);
  const [repo, setRepo] = useState<string | null>(null);
  const [compact, setCompact] = useState(false);
  const [backfill, setBackfill] = useState<BackfillProgress | null>(null);

  useEffect(() => {
    setActiveTab(initialTab);
    setSession(initialSessionId);
    setRepo(null);
  }, [initialTab, initialSessionId]);

  useEffect(() => {
    const subscription = onBackfillProgress(setBackfill);
    return () => {
      void subscription.then((unlisten) => unlisten());
    };
  }, []);

  function navigate(
    tab: DashboardTab = "analytics",
    sessionId?: string,
    repoId?: string,
  ) {
    document.documentElement.scrollTop = 0;
    setActiveTab(tab);
    setCompact(false);
    setSession(sessionId ?? null);
    setRepo(repoId ?? null);
  }

  const hudProps: HudAppProps = { onOpenDashboard: navigate };
  const pct =
    backfill && backfill.total_files > 0
      ? Math.min(
          100,
          Math.round((backfill.scanned_files * 100) / backfill.total_files),
        )
      : 0;

  return (
    <div className="workspace">
      <header className="mast">
        <div className="shell">
          <button className="brand" onClick={() => navigate("overview")}>
            <img src="/mark.svg" alt="" width="39" />
            DeepDeep
          </button>
          <nav aria-label="看板导航" role={embedded ? "tablist" : undefined}>
            {tabs.map(({ id, label, icon: Icon }) => (
              <button
                key={id}
                role={embedded ? "tab" : undefined}
                aria-label={
                  embedded && id === "overview"
                    ? "任务概览 · 悬浮桌面预览"
                    : embedded && id === "analytics"
                      ? "统计分析 · 历史分析 & 设置看板"
                      : label
                }
                aria-selected={embedded ? activeTab === id : undefined}
                aria-current={activeTab === id ? "page" : undefined}
                onClick={() => navigate(id)}
              >
                <Icon size={17} />
                {label}
              </button>
            ))}
          </nav>
          <div className="tools">
            {embedded && (
              <button
                className="mode"
                onClick={() => {
                  setActiveTab("overview");
                  setCompact(!compact);
                }}
              >
                {compact ? (
                  <Maximize2 size={16} />
                ) : (
                  <PictureInPicture2 size={17} />
                )}
                {compact ? "返回概览" : "悬浮预览"}
              </button>
            )}
            <button
              aria-label="设置与集成"
              title="设置与集成"
              className="gear"
              aria-current={activeTab === "settings" ? "page" : undefined}
              onClick={() => navigate("settings")}
            >
              <Settings size={20} />
            </button>
          </div>
        </div>
      </header>
      <main className="shell">
        {backfill && (
          <div
            role="status"
            data-testid="backfill-banner"
            className="import-banner"
          >
            {backfill.in_progress ? "正在导入历史记录" : "导入完成"}{" "}
            {backfill.current_agent && formatAgentLabel(backfill.current_agent)}
            <span>
              文件 {backfill.scanned_files}/{backfill.total_files} ({pct}%)
            </span>
            <span>已导入 {backfill.imported_sessions} 会话</span>
            {!backfill.in_progress && (
              <button onClick={() => setBackfill(null)}>关闭</button>
            )}
          </div>
        )}
        <Suspense fallback={<p role="status">加载中…</p>}>
          {activeTab === "overview" &&
            (compact ? (
              <div className="float-preview">
                <HudApp embeddedPreview {...hudProps} />
              </div>
            ) : (
              <Overview embedded={embedded} {...hudProps} />
            ))}
          {activeTab === "analytics" && (
            <AnalyticsView
              onNavigateHistory={(id) =>
                navigate("history", undefined, id ?? undefined)
              }
            />
          )}
          {activeTab === "history" && (
            <HistoryReplayView
              initialSessionId={session}
              initialRepoId={repo}
            />
          )}
          {activeTab === "settings" && <SettingsView />}
        </Suspense>
      </main>
    </div>
  );
}

export default DashboardApp;
