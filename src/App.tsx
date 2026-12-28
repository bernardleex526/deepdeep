import { useEffect, useState } from "react";
import { isTauriRuntime } from "./api/tauri";
import { DashboardApp, type DashboardTab } from "./dashboard/DashboardApp";
import { HudApp } from "./hud/HudApp";

export type AppRoute =
  | { kind: "hud" }
  | { kind: "dashboard"; tab: DashboardTab; sessionId: string | null }
  | { kind: "preview" };

function parseDashboardTab(raw: string | null | undefined): DashboardTab {
  if (
    raw === "overview" ||
    raw === "history" ||
    raw === "settings" ||
    raw === "analytics"
  ) {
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

  return route.kind === "dashboard" ? (
    <DashboardApp initialTab={route.tab} initialSessionId={route.sessionId} />
  ) : (
    <DashboardApp initialTab="overview" embedded />
  );
}

export default App;
