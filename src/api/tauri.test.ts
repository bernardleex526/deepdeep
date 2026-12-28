import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DEFAULT_WHALE_SKIN,
  dismissSession,
  exportArchive,
  focusSessionWindow,
  getAnalytics,
  getHudSnapshot,
  getSessionTrace,
  getSettings,
  importArchive,
  importSkinPack,
  installHooks,
  isTauriRuntime,
  listHistorySessions,
  listSkins,
  onHudAlert,
  onHudStateUpdated,
  onSkinChanged,
  pinSession,
  resetBrowserDemoEngine,
  retrainBaseline,
  setActiveSkin,
  setDemoMode,
  setHudMode,
  tickBrowserDemo,
  uninstallHooks,
  updateSettings,
} from "./tauri";
import type {
  HudAlert,
  HudSnapshot,
  MascotState,
  SkinChangedEvent,
} from "../types/ipc";

describe("api/tauri standalone browser demo engine", () => {
  beforeEach(() => {
    resetBrowserDemoEngine();
  });

  afterEach(() => {
    resetBrowserDemoEngine();
  });

  it("detects non-Tauri browser runtime cleanly", () => {
    expect(isTauriRuntime()).toBe(false);
  });

  it("ships complete default-whale skin manifest with 8 core + 3 interaction states", async () => {
    const skins = await listSkins();
    expect(skins.length).toBeGreaterThanOrEqual(1);

    const whale = skins.find((s) => s.id === "default-whale");
    expect(whale).toBeDefined();
    expect(whale?.schema_version).toBe(1);
    expect(whale?.renderer).toBe("svg-rig");
    expect(whale?.fallback_state).toBe("idle_sleep");

    const requiredStates: MascotState[] = [
      "idle_sleep",
      "exploring",
      "planning",
      "coding",
      "verifying",
      "waiting_approval",
      "retrying_stalled",
      "celebrating",
      "poked",
      "dragging",
      "edge_peek",
    ];
    for (const state of requiredStates) {
      expect(DEFAULT_WHALE_SKIN.states[state]).toBeDefined();
      expect(DEFAULT_WHALE_SKIN.states[state].type).toBe("svg-rig");
      expect(DEFAULT_WHALE_SKIN.dialogues[state]?.length ?? 0).toBeGreaterThan(
        0,
      );
    }
  });

  it("ticks single_smooth scenario from exploring through celebrating and emits done alert", async () => {
    await setDemoMode(true, "single_smooth");

    const alerts: HudAlert[] = [];
    const snapshots: HudSnapshot[] = [];
    const unlistenState = await onHudStateUpdated((s) => snapshots.push(s));
    const unlistenAlert = await onHudAlert((a) => alerts.push(a));

    const initial = await getHudSnapshot();
    expect(initial.sessions).toHaveLength(1);
    expect(initial.sessions[0].stage_progress.mode).toBe("explicit_step");
    expect(initial.sessions[0].plan_items).toHaveLength(5);
    expect(initial.sessions[0].plan_items[0].label).toBeTruthy();
    expect(initial.sessions[0].stage_progress.progress_pct).toBeLessThanOrEqual(
      98,
    );

    const mid = tickBrowserDemo(15_000);
    expect(mid.sessions[0].stage_progress.stage_kind).toBe("coding");
    expect(mid.sessions[0].stage_progress.progress_pct).toBeLessThanOrEqual(98);

    const done = tickBrowserDemo(24_000);
    expect(done.sessions[0].status).toBe("done");
    expect(done.sessions[0].mascot_state).toBe("celebrating");
    expect(done.sessions[0].stage_progress.progress_pct).toBe(100);
    expect(alerts.some((a) => a.kind === "done")).toBe(true);
    expect(snapshots.length).toBeGreaterThanOrEqual(2);

    unlistenState();
    unlistenAlert();
  });

  it("supports orca_parallel multi-worktree queue, pin_session, and dismiss_session", async () => {
    await setDemoMode(true, "orca_parallel");

    const snap = await getHudSnapshot();
    expect(snap.sessions).toHaveLength(4);
    expect(snap.sessions.every((s) => s.host_app === "orca")).toBe(true);

    await pinSession("sess_orca_ci");
    const pinnedSnap = await getHudSnapshot();
    expect(pinnedSnap.pinned_session_id).toBe("sess_orca_ci");
    expect(pinnedSnap.focus_session_id).toBe("sess_orca_ci");
    expect(
      pinnedSnap.sessions.find((s) => s.session_id === "sess_orca_ci")
        ?.is_pinned,
    ).toBe(true);

    await dismissSession("sess_orca_ci");
    const afterDismiss = await getHudSnapshot();
    expect(afterDismiss.sessions).toHaveLength(3);
    expect(afterDismiss.pinned_session_id).toBeNull();
    expect(
      afterDismiss.sessions.some((s) => s.session_id === "sess_orca_ci"),
    ).toBe(false);

    await pinSession(null);
    const unpinned = await getHudSnapshot();
    expect(unpinned.focus_session_id).toBe(unpinned.sessions[0].session_id);
  });

  it("preempts focus on waiting_approval and recovers on focus_session_window", async () => {
    await setDemoMode(true, "approval_preempt");

    const alerts: HudAlert[] = [];
    const unlisten = await onHudAlert((a) => alerts.push(a));

    const preempted = tickBrowserDemo(5_000);
    expect(preempted.focus_session_id).toBe("sess_appr_orca");
    expect(preempted.mascot_state).toBe("waiting_approval");
    expect(preempted.sessions[0].priority_score).toBe(100);
    expect(alerts.some((a) => a.kind === "waiting_approval")).toBe(true);

    const focusResult = await focusSessionWindow("sess_appr_orca");
    expect(focusResult.focused).toBe(true);
    expect(focusResult.needs_permission).toBe(false);

    const recovered = await getHudSnapshot();
    const orca = recovered.sessions.find(
      (s) => s.session_id === "sess_appr_orca",
    );
    expect(orca?.anomaly).toBeNull();
    expect(orca?.status).toBe("running");

    unlisten();
  });

  it("handles retry_overrun without freezing at 99% and recovers in stalled_recovery", async () => {
    await setDemoMode(true, "retry_overrun");

    const overrunSnap = tickBrowserDemo(14_000);
    const retrySess = overrunSnap.sessions[0];
    expect(retrySess.anomaly).toBe("retrying");
    expect(retrySess.retry_round).toBe(2);
    expect(retrySess.stage_progress.is_overrun).toBe(true);
    expect(retrySess.stage_progress.progress_pct).toBeLessThanOrEqual(96);
    expect(retrySess.stage_progress.eta_p50_ms).toBeGreaterThan(0);

    await setDemoMode(true, "stalled_recovery");
    const stalledSnap = tickBrowserDemo(6_000);
    expect(stalledSnap.sessions[0].anomaly).toBe("stalled");
    expect(stalledSnap.sessions[0].priority_score).toBe(85);
    expect(stalledSnap.mascot_state).toBe("retrying_stalled");

    const recoveredSnap = tickBrowserDemo(14_000);
    expect(recoveredSnap.sessions[0].anomaly).toBeNull();
    expect(recoveredSnap.sessions[0].status).toBe("running");
  });

  it("supports disabling demo mode into idle_sleep and changing HUD mode", async () => {
    await setHudMode("queue");
    expect((await getHudSnapshot()).hud_mode).toBe("queue");

    await setDemoMode(false);
    const idle = await getHudSnapshot();
    expect(idle.demo_mode).toBe(false);
    expect(idle.sessions).toHaveLength(0);
    expect(idle.mascot_state).toBe("idle_sleep");
  });

  it("provides filterable analytics, paginated history, and session trace mocks", async () => {
    const fullReport = await getAnalytics({});
    expect(fullReport.total_sessions).toBeGreaterThan(0);
    expect(fullReport.stage_breakdown).toHaveLength(5);
    expect(fullReport.slowest_commands.length).toBeGreaterThan(0);
    expect(fullReport.accuracy_trend.length).toBeGreaterThan(0);
    expect(fullReport.overall_p80_coverage).toBeGreaterThan(0.5);

    const repoReport = await getAnalytics({
      repo_id: "github.com/bernardleex526/deepdeep",
      agent: "claude_code",
      days: 30,
    });
    expect(repoReport.total_sessions).toBeLessThanOrEqual(
      fullReport.total_sessions,
    );
    expect(
      repoReport.slowest_commands.every(
        (c) => c.repo_id === "github.com/bernardleex526/deepdeep",
      ),
    ).toBe(true);

    const page1 = await listHistorySessions({ page: 1, page_size: 3 });
    expect(page1.items).toHaveLength(3);
    expect(page1.total).toBeGreaterThan(3);

    const searchPage = await listHistorySessions({
      search: "SQLite",
      page: 1,
      page_size: 10,
    });
    expect(searchPage.items.length).toBeGreaterThanOrEqual(1);

    const trace = await getSessionTrace(page1.items[0].session_id);
    expect(trace.session.session_id).toBe(page1.items[0].session_id);
    expect(trace.turns.length).toBeGreaterThan(0);
    expect(trace.stage_spans.length).toBeGreaterThan(0);
    expect(trace.events.length).toBeGreaterThan(0);
    expect(trace.predictions.length).toBeGreaterThan(0);
  });

  it("supports settings patch, skin switching, hooks, retrain, and archive mocks", async () => {
    const skinEvents: SkinChangedEvent[] = [];
    const unlistenSkin = await onSkinChanged((ev) => skinEvents.push(ev));

    const updated = await updateSettings({
      notifications: { muted: true, dnd_enabled: true, volume: 0.3 },
      hud: { always_visible: true },
    });
    expect(updated.notifications.muted).toBe(true);
    expect(updated.notifications.dnd_enabled).toBe(true);
    expect(updated.hud.always_visible).toBe(true);
    expect((await getSettings()).hud.always_visible).toBe(true);

    const snap = await getHudSnapshot();
    expect(snap.muted).toBe(true);
    expect(snap.dnd_enabled).toBe(true);

    const imported = await importSkinPack("/tmp/neon-whale.ddskin");
    expect(imported.id).toBe("neon-whale");

    const switched = await setActiveSkin(imported.id);
    expect(switched.id).toBe("neon-whale");
    expect(skinEvents).toHaveLength(1);
    expect(skinEvents[0].skin_id).toBe("neon-whale");

    const installed = await installHooks("codex");
    expect(installed.installed).toBe(true);
    expect(installed.backup_path).toBeTruthy();

    const uninstalled = await uninstallHooks("codex");
    expect(uninstalled.installed).toBe(false);

    const retrain = await retrainBaseline();
    expect(retrain.buckets_updated).toBeGreaterThan(0);
    expect(retrain.sessions_processed).toBeGreaterThan(0);

    const exported = await exportArchive("/tmp/deepdeep.sqlite");
    expect(exported.ok).toBe(true);
    expect(exported.bytes).toBeGreaterThan(0);

    const importedArchive = await importArchive("/tmp/deepdeep.sqlite");
    expect(importedArchive.ok).toBe(true);

    unlistenSkin();
  });

  it("isolates throwing event listeners without breaking subsequent subscribers", async () => {
    const goodHandler = vi.fn();
    const unlistenBad = await onHudStateUpdated(() => {
      throw new Error("subscriber failure");
    });
    const unlistenGood = await onHudStateUpdated(goodHandler);

    expect(() => tickBrowserDemo(500)).not.toThrow();
    expect(goodHandler).toHaveBeenCalledTimes(1);

    unlistenBad();
    unlistenGood();
  });
});
