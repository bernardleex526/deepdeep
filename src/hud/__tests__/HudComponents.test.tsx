import "@testing-library/jest-dom/vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DEFAULT_WHALE_SKIN,
  resetBrowserDemoEngine,
  setDemoMode,
} from "../../api/tauri";
import type { FocusResult, SessionProgressView } from "../../types/ipc";
import { DetailPopover } from "../DetailPopover";
import { FocusCapsule } from "../FocusCapsule";
import { HudApp } from "../HudApp";
import { TaskQueue } from "../TaskQueue";

function makeSession(
  overrides: Partial<SessionProgressView> = {},
): SessionProgressView {
  return {
    session_id: "sess_test_1",
    agent: "claude_code",
    host_app: "orca",
    model: "claude-sonnet-4",
    repo_id: "github.com/bernardleex526/deepdeep",
    repo_name: "deepdeep",
    cwd: "/worktrees/deepdeep-hud",
    branch: "feat/hud",
    title: "实现悬浮胶囊与鲸鱼娘动画",
    status: "running",
    archetype: "feature",
    anomaly: null,
    retry_round: 0,
    mascot_state: "coding",
    priority_score: 50,
    is_pinned: false,
    is_demo: true,
    active_tool: "Edit",
    active_command: "cargo test",
    stage_progress: {
      mode: "explicit_step",
      stage_kind: "coding",
      label: "2/4 编写胶囊与队列组件",
      step_index: 2,
      total_steps: 4,
      elapsed_ms: 42_000,
      progress_pct: 58,
      eta_p50_ms: 80_000,
      eta_p80_ms: 110_000,
      eta_low_ms: 60_000,
      eta_high_ms: 110_000,
      baseline_p50_ms: 50_000,
      baseline_p80_ms: 85_000,
      is_overrun: false,
      overrun_ms: 0,
    },
    turn_progress: {
      completed_units: 1,
      estimated_total_units: 4,
      elapsed_ms: 70_000,
      progress_pct: 42,
      eta_p50_ms: 130_000,
      eta_p80_ms: 170_000,
      eta_low_ms: 95_000,
      eta_high_ms: 175_000,
      pace_factor: 0.88,
    },
    plan_items: [
      {
        id: "p1",
        label: "梳理 IPC 契约",
        status: "completed",
        elapsed_ms: 28_000,
      },
      {
        id: "p2",
        label: "编写胶囊与队列组件",
        status: "in_progress",
        elapsed_ms: 42_000,
        estimated_ms: 50_000,
      },
      {
        id: "p3",
        label: "补充边界测试",
        status: "pending",
        estimated_ms: 35_000,
        is_added_dynamically: true,
      },
    ],
    confidence: "high",
    bucket_level: "L1",
    sample_count: 24,
    reason_text: "正在运行 cargo test（本仓库历史 P50 50s），之后还剩 2 步计划",
    llm_diagnostic: null,
    similar_sessions: [
      {
        session_id: "hist_01",
        title: "补全 HUD 悬浮窗交互",
        duration_ms: 145_000,
        ended_at_ms: Date.now() - 3_600_000,
        outcome: "completed",
      },
    ],
    started_at_ms: Date.now() - 70_000,
    last_event_at_ms: Date.now() - 300,
    subagent_count: 0,
    ...overrides,
  };
}

describe("hud/FocusCapsule", () => {
  afterEach(() => {
    cleanup();
  });

  it("formats honest ETA for high, medium, and low confidence + overrun badge", () => {
    const highSession = makeSession({ confidence: "high" });
    const bgSession = makeSession({
      session_id: "sess_test_2",
      branch: "fix/eta",
      anomaly: "waiting_approval",
      status: "waiting",
    });

    const { rerender } = render(
      <FocusCapsule
        focusSession={highSession}
        sessions={[highSession, bgSession]}
        mascotState="coding"
        skin={DEFAULT_WHALE_SKIN}
        hudMode="compact"
        speechBubble={null}
        onPoke={vi.fn()}
        onToggleQueue={vi.fn()}
        onToggleDetail={vi.fn()}
        onToggleEdgePeek={vi.fn()}
        onOpenDashboard={vi.fn()}
      />,
    );

    expect(screen.getByTestId("hud-eta-display")).toHaveTextContent("约 1m 20s");
    expect(screen.getByTestId("hud-parallel-badge")).toHaveTextContent("+1");

    const mediumSession = makeSession({
      confidence: "medium",
      stage_progress: {
        ...highSession.stage_progress,
        eta_low_ms: 60_000,
        eta_high_ms: 150_000,
      },
    });
    rerender(
      <FocusCapsule
        focusSession={mediumSession}
        sessions={[mediumSession]}
        mascotState="coding"
        skin={DEFAULT_WHALE_SKIN}
        hudMode="compact"
        speechBubble={null}
        onPoke={vi.fn()}
        onToggleQueue={vi.fn()}
        onToggleDetail={vi.fn()}
        onToggleEdgePeek={vi.fn()}
        onOpenDashboard={vi.fn()}
      />,
    );
    expect(screen.getByTestId("hud-eta-display")).toHaveTextContent("1m–2.5m");

    const lowOverrunSession = makeSession({
      confidence: "low",
      stage_progress: {
        ...highSession.stage_progress,
        eta_p50_ms: 180_000,
        eta_low_ms: 120_000,
        eta_high_ms: 300_000,
        is_overrun: true,
        overrun_ms: 18_000,
      },
    });
    rerender(
      <FocusCapsule
        focusSession={lowOverrunSession}
        sessions={[lowOverrunSession]}
        mascotState="retrying_stalled"
        skin={DEFAULT_WHALE_SKIN}
        hudMode="compact"
        speechBubble="别戳啦，尾巴要打结了！"
        onPoke={vi.fn()}
        onToggleQueue={vi.fn()}
        onToggleDetail={vi.fn()}
        onToggleEdgePeek={vi.fn()}
        onOpenDashboard={vi.fn()}
      />,
    );
    expect(screen.getByTestId("hud-eta-display")).toHaveTextContent("2m–5m · 校准中");
    expect(screen.getByTestId("hud-overrun-badge")).toHaveTextContent("重估 +18s");
    expect(screen.getByTestId("hud-speech-bubble")).toHaveTextContent(
      "别戳啦，尾巴要打结了！",
    );
  });

  it("renders edge_peek collapsed dock and fires poke + toggle callbacks", () => {
    const onPoke = vi.fn();
    const onToggleEdgePeek = vi.fn();
    const sess = makeSession();

    const { rerender } = render(
      <FocusCapsule
        focusSession={sess}
        sessions={[sess]}
        mascotState="coding"
        skin={DEFAULT_WHALE_SKIN}
        hudMode="compact"
        speechBubble={null}
        onPoke={onPoke}
        onToggleQueue={vi.fn()}
        onToggleDetail={vi.fn()}
        onToggleEdgePeek={onToggleEdgePeek}
        onOpenDashboard={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "戳一戳鲸鱼娘" }));
    expect(onPoke).toHaveBeenCalledTimes(1);

    rerender(
      <FocusCapsule
        focusSession={sess}
        sessions={[sess]}
        mascotState="edge_peek"
        skin={DEFAULT_WHALE_SKIN}
        hudMode="edge_peek"
        speechBubble={null}
        onPoke={onPoke}
        onToggleQueue={vi.fn()}
        onToggleDetail={vi.fn()}
        onToggleEdgePeek={onToggleEdgePeek}
        onOpenDashboard={vi.fn()}
      />,
    );

    const peekBtn = screen.getByTestId("hud-edge-peek");
    fireEvent.click(peekBtn);
    expect(onToggleEdgePeek).toHaveBeenCalledTimes(1);
  });
});

describe("hud/TaskQueue", () => {
  afterEach(() => {
    cleanup();
  });

  it("invokes pin, focus window, dismiss, and select handlers cleanly", () => {
    const s1 = makeSession({ session_id: "s1", branch: "feat/hud", is_pinned: false });
    const s2 = makeSession({
      session_id: "s2",
      agent: "codex",
      branch: "fix/eta",
      is_pinned: true,
    });
    const onSelect = vi.fn();
    const onPin = vi.fn();
    const onFocus = vi.fn();
    const onDismiss = vi.fn();
    const feedback: FocusResult = {
      focused: true,
      strategy: "demo_mock",
      needs_permission: false,
      permission_hint: null,
      message: "已模拟唤起 orca 窗口",
    };

    render(
      <TaskQueue
        sessions={[s1, s2]}
        focusSessionId="s1"
        selectedSessionId="s1"
        focusFeedback={feedback}
        onSelectSession={onSelect}
        onPinSession={onPin}
        onFocusWindow={onFocus}
        onDismissSession={onDismiss}
        onSwitchToDetail={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    expect(screen.getByTestId("queue-focus-feedback")).toHaveTextContent(
      "已模拟唤起 orca 窗口",
    );

    fireEvent.click(screen.getByRole("button", { name: "钉住 feat/hud" }));
    expect(onPin).toHaveBeenCalledWith("s1");

    fireEvent.click(screen.getByRole("button", { name: "取消钉住 fix/eta" }));
    expect(onPin).toHaveBeenCalledWith(null);

    fireEvent.click(screen.getByRole("button", { name: "唤起 feat/hud 窗口" }));
    expect(onFocus).toHaveBeenCalledWith("s1");

    fireEvent.click(screen.getByRole("button", { name: "隐藏 fix/eta" }));
    expect(onDismiss).toHaveBeenCalledWith("s2");
  });
});

describe("hud/DetailPopover", () => {
  afterEach(() => {
    cleanup();
  });

  it("renders explicit step checklist, P50/P80 markers, reason card, and similar session links", () => {
    const sess = makeSession({
      llm_diagnostic: "检测到测试夹具锁竞争，正在尝试隔离。",
    });
    const onOpenDashboard = vi.fn();

    render(
      <DetailPopover
        session={sess}
        sessionCount={3}
        focusFeedback={null}
        onFocusWindow={vi.fn()}
        onSwitchToQueue={vi.fn()}
        onOpenDashboard={onOpenDashboard}
        onClose={vi.fn()}
      />,
    );

    expect(screen.getByTestId("detail-plan-checklist")).toBeInTheDocument();
    expect(screen.getByText("新增")).toBeInTheDocument();
    expect(screen.getByTestId("marker-p50")).toHaveTextContent("P50 50s");
    expect(screen.getByTestId("marker-p80")).toHaveTextContent("P80 1m 25s");
    expect(screen.getByTestId("detail-reason-card")).toHaveTextContent(
      "L1 本仓库个性化",
    );
    expect(screen.getByText("检测到测试夹具锁竞争，正在尝试隔离。")).toBeInTheDocument();

    fireEvent.click(screen.getByText("补全 HUD 悬浮窗交互"));
    expect(onOpenDashboard).toHaveBeenCalledWith("history", "hist_01");
  });

  it("falls back to 5-stage implicit timeline when plan_items is empty", () => {
    const implicitSess = makeSession({
      plan_items: [],
      stage_progress: {
        ...makeSession().stage_progress,
        mode: "implicit_phase",
        stage_kind: "verifying",
        label: "测试验证 (Verifying)",
      },
    });

    render(
      <DetailPopover
        session={implicitSess}
        sessionCount={1}
        focusFeedback={null}
        onFocusWindow={vi.fn()}
        onSwitchToQueue={vi.fn()}
        onOpenDashboard={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    expect(screen.getByTestId("detail-stage-timeline")).toBeInTheDocument();
    expect(screen.getByText("验证")).toBeInTheDocument();
  });
});

describe("hud/HudApp integration", () => {
  beforeEach(() => {
    resetBrowserDemoEngine();
  });

  afterEach(() => {
    cleanup();
    resetBrowserDemoEngine();
  });

  it("hydrates from standalone demo engine, expands queue/detail, and responds to poke", async () => {
    await setDemoMode(true, "orca_parallel");
    const onOpenDashboard = vi.fn();

    render(<HudApp embeddedPreview onOpenDashboard={onOpenDashboard} />);

    // Wait for initial async snapshot hydration
    await waitFor(() => {
      expect(screen.getByTestId("hud-focus-capsule")).toBeInTheDocument();
    });

    expect(screen.getByTestId("hud-parallel-badge")).toHaveTextContent("+3");

    // Poke the mascot -> displays context-aware Chinese speech bubble
    fireEvent.click(screen.getByRole("button", { name: "戳一戳鲸鱼娘" }));
    expect(screen.getByTestId("hud-speech-bubble")).toBeInTheDocument();

    // Open expandable parallel queue
    fireEvent.click(screen.getByTestId("hud-parallel-badge"));
    expect(screen.getByTestId("hud-task-queue")).toBeInTheDocument();

    // Switch to DetailPopover
    fireEvent.click(screen.getByRole("button", { name: "预测拆解" }));
    expect(screen.getByTestId("hud-detail-popover")).toBeInTheDocument();

    // Collapse into Edge-Peek
    fireEvent.click(screen.getByRole("button", { name: "贴边半隐藏" }));
    expect(screen.getByTestId("hud-edge-peek")).toBeInTheDocument();
  });

  it("renders idle sleeping capsule with drag region when demo mode is disabled", async () => {
    await setDemoMode(false);
    const { container } = render(<HudApp embeddedPreview />);

    await waitFor(() => {
      expect(screen.getByTestId("hud-idle-capsule")).toBeInTheDocument();
    });
    expect(screen.getByText("深潜待命中…zzZ")).toBeInTheDocument();
    expect(
      container.querySelector('[data-testid="hud-idle-capsule"] [data-tauri-drag-region]'),
    ).toBeInTheDocument();
  });

  it("clears dragging state on window pointerup and respects edge_peek hover cooldown", async () => {
    await setDemoMode(true, "orca_parallel");
    const { container } = render(<HudApp embeddedPreview />);

    await waitFor(() => {
      expect(screen.getByTestId("hud-focus-capsule")).toBeInTheDocument();
    });

    // Trigger drag on grip, then release outside grip on window
    const grip = container.querySelector("[data-tauri-drag-region]") as HTMLElement;
    fireEvent.pointerDown(grip, { button: 0 });
    expect(
      container.querySelector('[data-mascot-state="dragging"]'),
    ).toBeInTheDocument();

    fireEvent.pointerUp(window);
    await waitFor(() => {
      expect(
        container.querySelector('[data-mascot-state="dragging"]'),
      ).not.toBeInTheDocument();
    });

    // Enter edge_peek -> immediate mouseEnter within 400ms cooldown must NOT bounce back out
    fireEvent.click(screen.getByRole("button", { name: "贴边半隐藏" }));
    const peekBtn = screen.getByTestId("hud-edge-peek");
    fireEvent.mouseEnter(peekBtn);
    expect(screen.getByTestId("hud-edge-peek")).toBeInTheDocument();

    // Direct click expands immediately
    fireEvent.click(peekBtn);
    expect(screen.getByTestId("hud-focus-capsule")).toBeInTheDocument();
  });

  it("suppresses alert banner when live snapshot updates dnd_enabled to true", async () => {
    const { tickBrowserDemo, updateSettings } = await import("../../api/tauri");
    await setDemoMode(true, "approval_preempt");
    render(<HudApp embeddedPreview />);

    await waitFor(() => {
      expect(screen.getByTestId("hud-focus-capsule")).toBeInTheDocument();
    });

    // Turn DND on after mount (updates hud:state_updated live snapshot)
    await act(async () => {
      await updateSettings({ notifications: { dnd_enabled: true } });
    });

    // Advance into approval alert window -> alert banner must stay suppressed
    act(() => {
      tickBrowserDemo(5_000);
    });
    expect(screen.queryByTestId("hud-alert-banner")).not.toBeInTheDocument();
  });
});
