/**
 * HudApp — Top-Level DeepDeep Floating HUD Orchestrator
 *
 * Connects `FocusCapsule`, `TaskQueue`, `DetailPopover`, and `MascotRenderer`
 * to the Tauri IPC layer (or Browser Standalone Demo Engine fallback), handles
 * key-node alert chimes & banners, poke/drag/edge-peek micro-interactions,
 * skin hot-reloading, and reduced-motion performance guards.
 */

import { BellRing, ExternalLink, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  DEFAULT_WHALE_SKIN,
  dismissSession,
  focusSessionWindow,
  getHudSnapshot,
  getSettings,
  listSkins,
  isTauriRuntime,
  onHudAlert,
  onHudStateUpdated,
  onSkinChanged,
  subscribeEvent,
  openDashboardWindow,
  pinSession,
  setDemoMode,
  setHudMode,
} from "../api/tauri";
import { configureChime, playChime, playCustomSfx } from "../audio/chime";
import type {
  AppSettings,
  FocusResult,
  HudAlert,
  HudMode,
  HudSnapshot,
  MascotState,
  SkinManifest,
} from "../types/ipc";
import { DetailPopover } from "./DetailPopover";
import { FocusCapsule } from "./FocusCapsule";
import { TaskQueue } from "./TaskQueue";
import { pickMascotDialogue } from "./format";
import { resolveAssetSrc } from "./mascot/MascotRenderer";

export interface HudAppProps {
  embeddedPreview?: boolean;
  onOpenDashboard?: (
    tab?: "analytics" | "history" | "settings",
    sessionId?: string,
  ) => void;
}

export function useHud({ onOpenDashboard }: HudAppProps, overview = false) {
  const [snapshot, setSnapshot] = useState<HudSnapshot | null>(null);
  const [settings, setSettings] = useState<Pick<
    AppSettings,
    "hud" | "notifications"
  > | null>(null);
  const [activeSkin, setActiveSkin] =
    useState<SkinManifest>(DEFAULT_WHALE_SKIN);
  const [localMode, setLocalMode] = useState<HudMode>("compact");
  const [selectedSessionId, setSelectedSessionId] = useState<string | null>(
    null,
  );
  const [focusFeedback, setFocusFeedback] = useState<FocusResult | null>(null);
  const [activeAlert, setActiveAlert] = useState<HudAlert | null>(null);

  // Micro-interaction ephemeral state (poke / drag / speech bubble)
  const [interactionOverride, setInteractionOverride] =
    useState<MascotState | null>(null);
  const [speechBubble, setSpeechBubble] = useState<string | null>(null);

  const pokeCountRef = useRef(0);
  const pokeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const bubbleTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const feedbackTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const alertTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const snapshotRef = useRef<HudSnapshot | null>(null);
  snapshotRef.current = snapshot;
  const settingsRef = useRef(settings);
  settingsRef.current = settings;
  const skinRef = useRef<SkinManifest>(activeSkin);
  skinRef.current = activeSkin;

  // Cleanup ephemeral timers on unmount
  useEffect(() => {
    return () => {
      if (pokeTimerRef.current) clearTimeout(pokeTimerRef.current);
      if (bubbleTimerRef.current) clearTimeout(bubbleTimerRef.current);
      if (feedbackTimerRef.current) clearTimeout(feedbackTimerRef.current);
      if (alertTimerRef.current) clearTimeout(alertTimerRef.current);
    };
  }, []);

  // Ensure dragging override always clears even if pointer releases outside grip or native drag swallows pointerup
  useEffect(() => {
    if (interactionOverride !== "dragging") return;
    const clearDrag = () => {
      setInteractionOverride((cur) => (cur === "dragging" ? null : cur));
    };
    window.addEventListener("pointerup", clearDrag);
    window.addEventListener("pointercancel", clearDrag);
    window.addEventListener("blur", clearDrag);
    const safetyTimer = setTimeout(clearDrag, 5000);
    return () => {
      window.removeEventListener("pointerup", clearDrag);
      window.removeEventListener("pointercancel", clearDrag);
      window.removeEventListener("blur", clearDrag);
      clearTimeout(safetyTimer);
    };
  }, [interactionOverride]);

  // Hydrate snapshot, settings, skins, and subscribe to push events
  useEffect(() => {
    let mounted = true;
    const unlisteners: Array<() => void> = [];

    void Promise.all([getHudSnapshot(), getSettings(), listSkins()]).then(
      ([snap, cfg, skins]) => {
        if (!mounted) return;
        snap = snapshotRef.current ?? snap;
        snapshotRef.current = snap;
        setSnapshot(snap);
        if (!overview && isTauriRuntime()) setLocalMode(snap.hud_mode);
        setSettings({ hud: cfg.hud, notifications: cfg.notifications });
        configureChime({
          muted: snap.muted,
          volume: cfg.notifications.volume,
        });
        const matched =
          skins.find((s) => s.id === snap.active_skin_id) ??
          skins.find((s) => s.id === cfg.hud.active_skin_id) ??
          DEFAULT_WHALE_SKIN;
        setActiveSkin(matched);
      },
    );

    void onHudStateUpdated((next) => {
      if (!mounted) return;
      const prev = snapshotRef.current;
      if (prev?.demo_scenario !== next.demo_scenario || next.dnd_enabled)
        setActiveAlert(null);
      snapshotRef.current = next;
      setSnapshot(next);
      if (prev?.muted !== next.muted) {
        configureChime({ muted: next.muted });
      }
    }).then((fn) => {
      if (mounted) unlisteners.push(fn);
      else fn();
    });

    void subscribeEvent("hud:preferences", ({ hud, notifications }) => {
      setSettings({ hud, notifications });
      configureChime({
        muted: notifications.muted,
        volume: notifications.volume,
      });
      if (!notifications.enabled) setActiveAlert(null);
    }).then((fn) => {
      if (mounted) unlisteners.push(fn);
      else fn();
    });

    void onSkinChanged((ev) => {
      if (!mounted) return;
      setActiveSkin(ev.manifest);
    }).then((fn) => {
      if (mounted) unlisteners.push(fn);
      else fn();
    });

    // The native floating window already plays each notification.
    void onHudAlert((alert) => {
      if (overview && isTauriRuntime()) return;
      if (!mounted) return;
      const liveSnap = snapshotRef.current;
      const cfg = settingsRef.current;
      const { dnd_start_hour: start, dnd_end_hour: end } =
        cfg?.notifications ?? {};
      const hour = new Date().getHours();
      const quiet =
        start != null &&
        end != null &&
        (start < end
          ? hour >= start && hour < end
          : start !== end && (hour >= start || hour < end));
      const dnd =
        quiet || (liveSnap?.dnd_enabled ?? cfg?.notifications.dnd_enabled);
      const muted = liveSnap?.muted ?? cfg?.notifications.muted ?? false;
      const enabled = cfg?.notifications.enabled ?? true;
      const kindAllowed =
        alert.kind === "done"
          ? (cfg?.notifications.on_done ?? true)
          : alert.kind === "waiting_approval"
            ? (cfg?.notifications.on_waiting_approval ?? true)
            : alert.kind === "stalled"
              ? (cfg?.notifications.on_stalled ?? true)
              : (cfg?.notifications.on_retrying ?? true);

      if (enabled && !dnd && kindAllowed) {
        setActiveAlert(alert);
        if (alertTimerRef.current) clearTimeout(alertTimerRef.current);
        alertTimerRef.current = setTimeout(() => {
          setActiveAlert((cur) =>
            cur?.alert_id === alert.alert_id ? null : cur,
          );
        }, 6500);

        if (!muted && alert.sound) {
          const customSfx = skinRef.current.sfx?.[alert.kind];
          if (customSfx) {
            const resolvedSfxUrl = resolveAssetSrc(customSfx);
            void playCustomSfx(resolvedSfxUrl, {
              volume: cfg?.notifications.volume,
              muted,
            }).then((ok) => {
              if (!ok) {
                playChime(alert.kind, {
                  volume: cfg?.notifications.volume,
                  muted,
                });
              }
            });
          } else {
            playChime(alert.kind, {
              volume: cfg?.notifications.volume,
              muted,
            });
          }
        }
      }
    }).then((fn) => {
      if (mounted) unlisteners.push(fn);
      else fn();
    });

    return () => {
      mounted = false;
      for (const fn of unlisteners) fn();
    };
  }, []);

  // Escape collapses queue/detail back to compact mode
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (
        e.key === "Escape" &&
        (localMode === "queue" || localMode === "detail")
      ) {
        setLocalMode("compact");
        if (!overview) void setHudMode("compact");
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [localMode, overview]);

  const sessions = snapshot?.sessions ?? [];
  const focusSession =
    sessions.find((s) => s.session_id === snapshot?.focus_session_id) ?? null;
  const detailSession = selectedSessionId
    ? (sessions.find((s) => s.session_id === selectedSessionId) ?? null)
    : focusSession;

  const autoHidden = useRef(false);
  const idle =
    snapshot?.sessions.length === 0 && localMode === "compact" && !speechBubble;
  const hud = settings?.hud;
  useEffect(() => {
    if (overview || !isTauriRuntime() || !hud) return;
    if (!idle || hud.always_visible) {
      if (autoHidden.current) {
        autoHidden.current = false;
        void import("@tauri-apps/api/window").then(({ getCurrentWindow }) =>
          getCurrentWindow().show(),
        );
      }
      return;
    }
    let cancelled = false;
    const timer = setTimeout(async () => {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      const win = getCurrentWindow();
      if ((await win.isVisible()) && !cancelled) {
        autoHidden.current = true;
        await win.hide();
      }
    }, hud.auto_hide_delay_secs * 1000);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [overview, idle, hud]);

  const changeMode = useCallback(
    (next: HudMode) => {
      setLocalMode(next);
      if (!overview) void setHudMode(next);
    },
    [overview],
  );

  useEffect(() => {
    if (snapshot && selectedSessionId && !detailSession) {
      setSelectedSessionId(null);
      if (localMode === "detail") changeMode("compact");
    }
    if (snapshot && localMode === "queue" && !sessions.length)
      changeMode("compact");
  }, [
    snapshot,
    selectedSessionId,
    detailSession,
    localMode,
    sessions.length,
    changeMode,
  ]);

  const showBubble = useCallback((text: string, durationMs = 3200) => {
    setSpeechBubble(text);
    if (bubbleTimerRef.current) clearTimeout(bubbleTimerRef.current);
    bubbleTimerRef.current = setTimeout(() => {
      setSpeechBubble(null);
    }, durationMs);
  }, []);

  const handlePoke = useCallback(() => {
    pokeCountRef.current += 1;
    setInteractionOverride("poked");
    if (pokeTimerRef.current) clearTimeout(pokeTimerRef.current);
    pokeTimerRef.current = setTimeout(() => {
      setInteractionOverride((cur) => (cur === "poked" ? null : cur));
    }, 1450);

    const line = pickMascotDialogue(
      activeSkin,
      "poked",
      focusSession,
      pokeCountRef.current,
    );
    showBubble(line, 3200);

    const muted =
      snapshot?.muted || snapshot?.dnd_enabled || settings?.notifications.muted;
    playChime("poke", {
      muted,
      volume: settings?.notifications.volume ?? 0.6,
    });
  }, [
    activeSkin,
    focusSession,
    settings,
    showBubble,
    snapshot?.muted,
    snapshot?.dnd_enabled,
  ]);

  const handleDragStart = useCallback(() => {
    setInteractionOverride("dragging");
    const line = pickMascotDialogue(activeSkin, "dragging", focusSession, 0);
    showBubble(line, 2400);
  }, [activeSkin, focusSession, showBubble]);

  const handleDragEnd = useCallback(() => {
    setInteractionOverride((cur) => (cur === "dragging" ? null : cur));
  }, []);

  const handleOpenDashboard = useCallback(
    (tab?: "analytics" | "history" | "settings", sessionId?: string) => {
      if (onOpenDashboard) {
        onOpenDashboard(tab, sessionId);
        return;
      }
      void openDashboardWindow(tab, sessionId);
    },
    [onOpenDashboard],
  );

  const handlePinSession = useCallback((sessionId: string | null) => {
    void pinSession(sessionId);
  }, []);

  const handleDismissSession = useCallback(
    (sessionId: string) => {
      if (selectedSessionId === sessionId) {
        setSelectedSessionId(null);
      }
      void dismissSession(sessionId);
    },
    [selectedSessionId],
  );

  const handleFocusWindow = useCallback((sessionId: string) => {
    setActiveAlert((alert) => (alert?.session_id === sessionId ? null : alert));
    void focusSessionWindow(sessionId).then((res) => {
      setFocusFeedback(res);
      if (feedbackTimerRef.current) clearTimeout(feedbackTimerRef.current);
      feedbackTimerRef.current = setTimeout(() => {
        setFocusFeedback(null);
      }, 4000);
    });
  }, []);

  const handleToggleQueue = useCallback(() => {
    changeMode(localMode === "queue" ? "compact" : "queue");
  }, [changeMode, localMode]);

  const handleToggleDetail = useCallback(() => {
    if (localMode === "detail") {
      changeMode("compact");
    } else {
      setSelectedSessionId(focusSession?.session_id ?? null);
      changeMode("detail");
    }
  }, [changeMode, focusSession?.session_id, localMode]);

  const handleToggleEdgePeek = useCallback(() => {
    changeMode(localMode === "edge_peek" ? "compact" : "edge_peek");
  }, [changeMode, localMode]);

  const handleSelectFromQueue = useCallback(
    (sessionId: string) => {
      setSelectedSessionId(sessionId);
      changeMode("detail");
    },
    [changeMode],
  );

  const handleStartDemo = useCallback(() => {
    void setDemoMode(true, "orca_parallel");
  }, []);

  const effectiveMascotState: MascotState =
    localMode === "edge_peek"
      ? "edge_peek"
      : (interactionOverride ?? snapshot?.mascot_state ?? "idle_sleep");

  const reducedMotion = settings?.hud.reduced_motion ?? false;
  const allowPeek = settings?.hud.edge_peek_enabled ?? true;
  useEffect(() => {
    if (!allowPeek && localMode === "edge_peek") changeMode("compact");
  }, [allowPeek, localMode, changeMode]);

  const alertBanner = activeAlert && localMode !== "edge_peek" && (
    <div
      role="alert"
      data-testid="hud-alert-banner"
      className={`mb-2 flex w-[364px] items-center justify-between gap-2 rounded-xl border px-3 py-2 text-[11px] shadow-lg backdrop-blur-xl ${
        activeAlert.kind === "waiting_approval"
          ? "border-amber-400/40 bg-amber-950/85 text-white"
          : activeAlert.kind === "done"
            ? "border-sky-400/40 bg-blue-700 text-white"
            : "border-rose-400/40 bg-rose-950/85 text-white"
      }`}
    >
      <div className="flex min-w-0 items-center gap-2">
        <BellRing className="h-3.5 w-3.5 shrink-0" />
        <div className="min-w-0">
          <p className="truncate font-semibold">{activeAlert.title}</p>
          <p className="truncate text-[10px] opacity-85">
            {activeAlert.message}
          </p>
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-1">
        {activeAlert.kind !== "done" && (
          <button
            type="button"
            onClick={() => {
              handleFocusWindow(activeAlert.session_id);
              setActiveAlert(null);
            }}
            className="inline-flex items-center gap-1 rounded-md bg-white/12 px-2 py-0.5 text-[10px] font-medium transition hover:bg-white/22"
          >
            <ExternalLink className="h-2.5 w-2.5" />
            查看
          </button>
        )}
        <button
          type="button"
          onClick={() => setActiveAlert(null)}
          aria-label="关闭提醒"
          className="rounded p-0.5 opacity-75 transition hover:bg-white/10 hover:opacity-100"
        >
          <X className="h-3 w-3" />
        </button>
      </div>
    </div>
  );
  const detailPanel = localMode === "detail" && detailSession && (
    <DetailPopover
      session={detailSession}
      sessionCount={sessions.length}
      focusFeedback={focusFeedback}
      onFocusWindow={handleFocusWindow}
      onSwitchToQueue={() => changeMode(overview ? "compact" : "queue")}
      onOpenDashboard={handleOpenDashboard}
      onClose={() => changeMode("compact")}
    />
  );

  return {
    snapshot,
    allowPeek,
    sessions,
    localMode,
    focusSession,
    detailSession,
    focusFeedback,
    activeSkin,
    effectiveMascotState,
    speechBubble,
    reducedMotion,
    alertBanner,
    detailPanel,
    handlePoke,
    handleDragStart,
    handleDragEnd,
    handleOpenDashboard,
    handleStartDemo,
    handleSelectFromQueue,
    handleToggleQueue,
    handleToggleDetail,
    handleToggleEdgePeek,
    handlePinSession,
    handleFocusWindow,
    handleDismissSession,
    changeMode,
  };
}

export function HudApp({
  embeddedPreview = false,
  onOpenDashboard,
}: HudAppProps = {}) {
  const {
    allowPeek,
    sessions,
    localMode,
    focusSession,
    detailSession,
    focusFeedback,
    activeSkin,
    effectiveMascotState,
    speechBubble,
    reducedMotion,
    alertBanner,
    detailPanel,
    handlePoke,
    handleDragStart,
    handleDragEnd,
    handleOpenDashboard,
    handleStartDemo,
    handleSelectFromQueue,
    handleToggleQueue,
    handleToggleDetail,
    handleToggleEdgePeek,
    handlePinSession,
    handleFocusWindow,
    handleDismissSession,
    changeMode,
  } = useHud({ onOpenDashboard });

  return (
    <div
      data-testid="deepdeep-hud-root"
      data-reduced-motion={reducedMotion ? "true" : "false"}
      className={`hud relative inline-flex max-w-full flex-col items-end font-sans text-slate-100 ${
        embeddedPreview ? "p-2" : "p-3"
      }`}
    >
      {alertBanner}
      {/* Compact Focus Capsule (or Edge-Peek Dock) */}
      <FocusCapsule
        focusSession={focusSession}
        sessions={sessions}
        mascotState={effectiveMascotState}
        skin={activeSkin}
        hudMode={localMode}
        speechBubble={speechBubble}
        paused={reducedMotion}
        allowPeek={allowPeek}
        onPoke={handlePoke}
        onToggleQueue={handleToggleQueue}
        onToggleDetail={handleToggleDetail}
        onToggleEdgePeek={handleToggleEdgePeek}
        onOpenDashboard={() => handleOpenDashboard("analytics")}
        onStartDemo={handleStartDemo}
        onDragStart={handleDragStart}
        onDragEnd={handleDragEnd}
      />

      {/* Expandable Multi-Agent Queue */}
      {localMode === "queue" && (
        <TaskQueue
          sessions={sessions}
          focusSessionId={focusSession?.session_id ?? null}
          selectedSessionId={detailSession?.session_id ?? null}
          focusFeedback={focusFeedback}
          onSelectSession={handleSelectFromQueue}
          onPinSession={handlePinSession}
          onFocusWindow={handleFocusWindow}
          onDismissSession={handleDismissSession}
          onSwitchToDetail={() => changeMode("detail")}
          onClose={() => changeMode("compact")}
        />
      )}

      {detailPanel}
    </div>
  );
}

export default HudApp;
