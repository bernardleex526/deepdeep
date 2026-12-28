import { useCallback, useEffect, useState } from "react";
import {
  BarChart3,
  Layers,
  Moon,
  Sparkles,
  Terminal,
  Waves,
} from "lucide-react";
import {
  getHudSnapshot,
  isTauriRuntime,
  onHudStateUpdated,
  setDemoMode,
} from "./api/tauri";
import { DashboardApp, type DashboardTab } from "./dashboard/DashboardApp";
import { DEMO_SCENARIOS } from "./dashboard/format";
import { HudApp } from "./hud/HudApp";
import type { DemoScenario, HudSnapshot } from "./types/ipc";

export type AppRoute =
  | { kind: "hud" }
  | { kind: "dashboard"; tab: DashboardTab; sessionId: string | null }
  | { kind: "preview" };

function parseDashboardTab(raw: string | null | undefined): DashboardTab {
  if (raw === "history" || raw === "settings" || raw === "analytics") {
    return raw;
  }
  return "analytics";
}

function getTauriWindowLabel(): string | null {
  if (typeof window === "undefined") return null;
  const win = window as unknown as {
    __TAURI_INTERNALS__?: {
      metadata?: {
        currentWindow?: { label?: string };
      };
    };
  };
  return win.__TAURI_INTERNALS__?.metadata?.currentWindow?.label ?? null;
}

export function resolveAppRoute(): AppRoute {
  if (typeof window === "undefined") {
    return { kind: "preview" };
  }

  const rawHash = window.location.hash.replace(/^#\/?/, "").trim();
  const [hashPath, hashQuery = ""] = rawHash.split("?");
  const params = new URLSearchParams(window.location.search);
  const hashParams = new URLSearchParams(hashQuery);
  const viewParam = params.get("view");
  const tabParam = params.get("tab") ?? hashParams.get("tab");
  const sessionParam = params.get("session") ?? hashParams.get("session");

  const [hashHead, hashSub] = hashPath.split("/");

  if (hashHead === "hud") {
    return { kind: "hud" };
  }

  if (hashHead === "dashboard") {
    return {
      kind: "dashboard",
      tab: parseDashboardTab(
        hashParams.get("tab") ?? hashSub ?? params.get("tab"),
      ),
      sessionId: hashParams.get("session") ?? params.get("session") ?? null,
    };
  }

  if (viewParam === "hud") {
    return { kind: "hud" };
  }

  if (viewParam === "dashboard") {
    return {
      kind: "dashboard",
      tab: parseDashboardTab(tabParam),
      sessionId: sessionParam || null,
    };
  }

  if (isTauriRuntime()) {
    const label = getTauriWindowLabel();
    if (label === "dashboard") {
      return {
        kind: "dashboard",
        tab: parseDashboardTab(tabParam),
        sessionId: sessionParam || null,
      };
    }
    return { kind: "hud" };
  }

  return { kind: "preview" };
}

function BrowserPreviewWorkspace() {
  const [workspaceMode, setWorkspaceMode] = useState<"preview" | "dashboard">(
    "preview",
  );
  const [dashboardTab, setDashboardTab] = useState<DashboardTab>("analytics");
  const [dashboardSessionId, setDashboardSessionId] = useState<string | null>(
    null,
  );
  const [snapshot, setSnapshot] = useState<HudSnapshot | null>(null);
  const [switchingScenario, setSwitchingScenario] = useState(false);

  const handleOpenDashboard = useCallback(
    (tab?: DashboardTab, sessionId?: string) => {
      setDashboardTab(parseDashboardTab(tab));
      setDashboardSessionId(sessionId ?? null);
      setWorkspaceMode("dashboard");
    },
    [],
  );

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;

    void getHudSnapshot().then((initial) => {
      if (active) setSnapshot(initial);
    });

    void onHudStateUpdated((next) => {
      if (active) setSnapshot(next);
    }).then((fn) => {
      if (active) {
        unlisten = fn;
      } else {
        fn();
      }
    });

    const onOpenDashboardEvent = (ev: Event) => {
      const detail = (ev as CustomEvent<{ tab?: string; sessionId?: string }>)
        .detail;
      handleOpenDashboard(
        parseDashboardTab(detail?.tab),
        detail?.sessionId ?? undefined,
      );
    };

    window.addEventListener("deepdeep:open_dashboard", onOpenDashboardEvent);

    return () => {
      active = false;
      unlisten?.();
      window.removeEventListener(
        "deepdeep:open_dashboard",
        onOpenDashboardEvent,
      );
    };
  }, [handleOpenDashboard]);

  const handleSelectScenario = async (scenario: DemoScenario) => {
    setSwitchingScenario(true);
    try {
      await setDemoMode(true, scenario);
      const next = await getHudSnapshot();
      setSnapshot(next);
    } finally {
      setSwitchingScenario(false);
    }
  };

  const handleToggleIdle = async () => {
    setSwitchingScenario(true);
    try {
      await setDemoMode(false);
      const next = await getHudSnapshot();
      setSnapshot(next);
    } finally {
      setSwitchingScenario(false);
    }
  };

  const activeScenarioMeta = DEMO_SCENARIOS.find(
    (s) => s.id === snapshot?.demo_scenario,
  );

  return (
    <div className="flex min-h-screen flex-col bg-abyss-950 text-slate-100">
      {/* Top Preview Workspace Bar */}
      <header className="sticky top-0 z-30 flex h-13 items-center justify-between gap-3 border-b border-abyss-800/90 bg-abyss-900/90 px-4 backdrop-blur-md">
        <div className="flex items-center gap-2.5">
          <div className="flex h-7 w-7 items-center justify-center rounded-lg border border-sky-400/35 bg-sky-500/15 text-whale-coding">
            <Waves className="h-4 w-4" />
          </div>
          <span className="text-sm font-semibold tracking-tight text-slate-50">
            DeepDeep
          </span>
          <span className="hidden rounded-full border border-abyss-700 bg-abyss-950 px-2 py-0.5 text-[10px] text-sky-300/90 sm:inline-block">
            交互预览工作台
          </span>
        </div>

        {/* Workspace Tab Switcher */}
        <div
          role="tablist"
          aria-label="工作台视图切换"
          className="inline-flex rounded-xl border border-abyss-700 bg-abyss-950 p-1"
        >
          <button
            type="button"
            role="tab"
            aria-selected={workspaceMode === "preview"}
            onClick={() => setWorkspaceMode("preview")}
            className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition ${
              workspaceMode === "preview"
                ? "bg-whale-coding/20 text-sky-100 ring-1 ring-whale-coding/40"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            <Layers className="h-3.5 w-3.5" />
            悬浮桌面预览
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={workspaceMode === "dashboard"}
            onClick={() => setWorkspaceMode("dashboard")}
            className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition ${
              workspaceMode === "dashboard"
                ? "bg-whale-coding/20 text-sky-100 ring-1 ring-whale-coding/40"
                : "text-slate-400 hover:text-slate-200"
            }`}
          >
            <BarChart3 className="h-3.5 w-3.5" />
            历史分析 & 设置看板
          </button>
        </div>

        <div className="hidden items-center gap-2 text-[11px] text-slate-400 lg:flex">
          <span className="inline-flex items-center gap-1.5 rounded-full border border-abyss-700 bg-abyss-950 px-2.5 py-1">
            <span
              className={`h-2 w-2 rounded-full ${
                snapshot?.demo_mode ? "bg-whale-verifying" : "bg-whale-idle"
              }`}
            />
            {snapshot?.demo_mode
              ? `演示场景：${activeScenarioMeta?.shortTitle ?? snapshot.demo_scenario}`
              : "空闲休眠态"}
          </span>
        </div>
      </header>

      {workspaceMode === "dashboard" ? (
        <DashboardApp
          initialTab={dashboardTab}
          initialSessionId={dashboardSessionId}
          embedded
          onBackToPreview={() => setWorkspaceMode("preview")}
        />
      ) : (
        /* Simulated Dark Desktop Canvas with Live Floating HUD + Bottom Demo Dock */
        <main className="relative flex flex-1 flex-col overflow-hidden bg-abyss-950">
          {/* Ambient Deep-Ocean Wallpaper Glow */}
          <div
            aria-hidden="true"
            className="pointer-events-none absolute inset-0"
            style={{
              background:
                "radial-gradient(circle at 20% 20%, rgba(34, 211, 238, 0.12), transparent 45%), radial-gradient(circle at 80% 25%, rgba(99, 102, 241, 0.14), transparent 45%), radial-gradient(circle at 50% 90%, rgba(56, 189, 248, 0.10), transparent 50%)",
            }}
          />

          {/* Simulated Desktop Menu Bar + Background Mock IDE / Terminal Window */}
          <div className="relative mx-auto flex w-full max-w-6xl flex-1 flex-col justify-between px-4 pt-6 pb-28 sm:px-8">
            <div className="grid grid-cols-1 items-start gap-6 lg:grid-cols-12">
              {/* Decorative Mock Developer Workspace Backdrop */}
              <div
                aria-hidden="true"
                className="hidden overflow-hidden rounded-2xl border border-abyss-800/80 bg-abyss-900/55 shadow-2xl backdrop-blur-sm lg:col-span-6 lg:block"
              >
                <div className="flex items-center justify-between border-b border-abyss-800/90 bg-abyss-900/90 px-4 py-2.5">
                  <div className="flex items-center gap-1.5">
                    <span className="h-2.5 w-2.5 rounded-full bg-rose-400/70" />
                    <span className="h-2.5 w-2.5 rounded-full bg-amber-400/70" />
                    <span className="h-2.5 w-2.5 rounded-full bg-emerald-400/70" />
                  </div>
                  <div className="flex items-center gap-2 font-mono text-[11px] text-slate-400">
                    <Terminal className="h-3.5 w-3.5 text-whale-exploring" />
                    Orca · bernardleex526/deepdeep (4 worktrees)
                  </div>
                  <span className="text-[10px] text-slate-500">macOS / Win</span>
                </div>

                <div className="space-y-3 p-4 font-mono text-xs leading-relaxed text-slate-400">
                  <div className="flex items-center justify-between rounded-lg border border-abyss-800 bg-abyss-950/70 px-3 py-2 text-[11px]">
                    <span className="text-sky-300">feat/hud-design</span>
                    <span className="text-emerald-300">Claude Code · active</span>
                  </div>
                  <div className="flex items-center justify-between rounded-lg border border-abyss-800 bg-abyss-950/70 px-3 py-2 text-[11px]">
                    <span className="text-violet-300">fix/eta-survival</span>
                    <span className="text-amber-300">Codex · verifying</span>
                  </div>
                  <div className="flex items-center justify-between rounded-lg border border-abyss-800 bg-abyss-950/70 px-3 py-2 text-[11px]">
                    <span className="text-cyan-300">feat/backfill</span>
                    <span className="text-sky-300">Antigravity · coding</span>
                  </div>
                  <div className="rounded-lg border border-abyss-800/80 bg-abyss-950/80 p-3 text-[11px] text-slate-400">
                    <div className="text-slate-500">
                      $ cargo test -p deepdeep-core --lib
                    </div>
                    <div className="mt-1 text-emerald-300/90">
                      running 42 tests ... ok. 42 passed; 0 failed
                    </div>
                    <div className="mt-1 text-sky-300/80">
                      &gt; DeepDeep 悬浮鲸鱼娘正在右上角静静陪跑，点击胶囊可展开队列与预测拆解
                    </div>
                  </div>
                </div>
              </div>

              {/* Live Floating HUD Showcase Zone */}
              <div className="flex flex-col items-center lg:col-span-6 lg:items-end">
                <div className="mb-3 flex flex-wrap items-center gap-2 text-[11px] text-sky-200/80">
                  <Sparkles className="h-3.5 w-3.5 text-whale-coding" />
                  <span>
                    实时悬浮 HUD（支持戳一戳鲸鱼娘、展开多 Agent 队列、查看预测拆解、贴边偷看）
                  </span>
                </div>
                <div className="w-full max-w-[420px]">
                  <HudApp
                    embeddedPreview
                    onOpenDashboard={handleOpenDashboard}
                  />
                </div>
              </div>
            </div>
          </div>

          {/* Floating Bottom Demo Scenario Dock */}
          <div className="pointer-events-none fixed right-0 bottom-4 left-0 z-20 flex justify-center px-3">
            <div
              role="toolbar"
              aria-label="模拟演示场景切换栏"
              className="pointer-events-auto flex max-w-full flex-wrap items-center justify-center gap-1.5 rounded-2xl border border-sky-400/25 bg-abyss-900/90 p-2 shadow-2xl backdrop-blur-xl"
            >
              {DEMO_SCENARIOS.map((sc) => {
                const active =
                  Boolean(snapshot?.demo_mode) &&
                  snapshot?.demo_scenario === sc.id;
                return (
                  <button
                    key={sc.id}
                    type="button"
                    disabled={switchingScenario}
                    aria-pressed={active}
                    onClick={() => void handleSelectScenario(sc.id)}
                    title={sc.description}
                    className={`rounded-xl px-3 py-1.5 text-xs font-medium transition ${
                      active
                        ? "border border-sky-400/45 bg-sky-500/20 text-sky-100 shadow-sm"
                        : "border border-transparent bg-abyss-950/60 text-slate-300 hover:border-abyss-700 hover:bg-abyss-850 hover:text-slate-100"
                    }`}
                  >
                    {sc.shortTitle}
                  </button>
                );
              })}

              <div className="mx-1 hidden h-5 w-px bg-abyss-700 sm:block" />

              <button
                type="button"
                disabled={switchingScenario}
                aria-pressed={snapshot?.demo_mode === false}
                onClick={() => void handleToggleIdle()}
                className={`inline-flex items-center gap-1 rounded-xl px-3 py-1.5 text-xs font-medium transition ${
                  snapshot?.demo_mode === false
                    ? "border border-indigo-400/45 bg-indigo-500/20 text-indigo-100"
                    : "border border-transparent bg-abyss-950/60 text-slate-400 hover:border-abyss-700 hover:text-slate-200"
                }`}
              >
                <Moon className="h-3.5 w-3.5" />
                空闲休眠
              </button>
            </div>
          </div>
        </main>
      )}
    </div>
  );
}

export function App() {
  const [route, setRoute] = useState<AppRoute>(() => resolveAppRoute());

  useEffect(() => {
    const syncRoute = () => setRoute(resolveAppRoute());
    window.addEventListener("hashchange", syncRoute);
    window.addEventListener("popstate", syncRoute);
    return () => {
      window.removeEventListener("hashchange", syncRoute);
      window.removeEventListener("popstate", syncRoute);
    };
  }, []);

  useEffect(() => {
    const isHud = route.kind === "hud";
    if (isHud) {
      document.documentElement.classList.add("hud-window");
    } else {
      document.documentElement.classList.remove("hud-window");
    }
    return () => {
      document.documentElement.classList.remove("hud-window");
    };
  }, [route.kind]);

  if (route.kind === "hud") {
    return (
      <HudApp
        onOpenDashboard={
          isTauriRuntime()
            ? undefined
            : (tab, sessionId) => {
                const hashPath = `#dashboard${tab ? `/${tab}` : ""}`;
                const query = sessionId
                  ? `?session=${encodeURIComponent(sessionId)}`
                  : "";
                window.location.hash = `${hashPath}${query}`;
              }
        }
      />
    );
  }

  if (route.kind === "dashboard") {
    return (
      <DashboardApp
        initialTab={route.tab}
        initialSessionId={route.sessionId}
      />
    );
  }

  return <BrowserPreviewWorkspace />;
}

export default App;
