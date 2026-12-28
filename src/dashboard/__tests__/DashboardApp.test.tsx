import "@testing-library/jest-dom/vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../../App";
import * as tauriApi from "../../api/tauri";
import { resetBrowserDemoEngine } from "../../api/tauri";
import { DashboardApp } from "../DashboardApp";

describe("DashboardApp & App routing", () => {
  beforeEach(() => {
    resetBrowserDemoEngine();
    window.history.replaceState({}, "", "/");
    window.location.hash = "";
    document.documentElement.classList.remove("hud-window");
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    resetBrowserDemoEngine();
    window.location.hash = "";
    document.documentElement.classList.remove("hud-window");
  });

  it("navigates between analytics, history, and settings tabs in DashboardApp", async () => {
    render(<DashboardApp initialTab="analytics" />);

    expect(
      await screen.findByTestId("kpi-total-sessions"),
    ).toBeInTheDocument();

    fireEvent.click(screen.getAllByRole("button", { name: "历史复盘" })[0]);
    expect(
      await screen.findByLabelText("搜索历史会话"),
    ).toBeInTheDocument();

    fireEvent.click(screen.getAllByRole("button", { name: "设置与集成" })[0]);
    expect(
      await screen.findByTestId("llm-privacy-banner"),
    ).toBeInTheDocument();
  });

  it("renders Browser Preview Workspace by default and switches between HUD preview and Dashboard", async () => {
    const demoSpy = vi.spyOn(tauriApi, "setDemoMode");
    render(<App />);

    expect(
      screen.getByRole("tab", { name: /悬浮桌面预览/ }),
    ).toHaveAttribute("aria-selected", "true");
    expect(
      screen.getByRole("toolbar", { name: "模拟演示场景切换栏" }),
    ).toBeInTheDocument();

    // Switch demo scenario from floating dock
    fireEvent.click(screen.getByRole("button", { name: "审批抢占" }));
    await waitFor(() => {
      expect(demoSpy).toHaveBeenCalledWith(true, "approval_preempt");
    });

    // Flip to dashboard tab
    fireEvent.click(
      screen.getByRole("tab", { name: /历史分析 & 设置看板/ }),
    );
    expect(
      await screen.findByTestId("kpi-total-sessions"),
    ).toBeInTheDocument();
  });

  it("adds hud-window class on #hud route and renders DashboardApp on #dashboard route", async () => {
    window.location.hash = "#hud";
    const { unmount } = render(<App />);

    await waitFor(() => {
      expect(document.documentElement.classList.contains("hud-window")).toBe(
        true,
      );
    });
    unmount();

    window.location.hash = "#dashboard/settings";
    render(<App />);

    await waitFor(() => {
      expect(document.documentElement.classList.contains("hud-window")).toBe(
        false,
      );
    });
    expect(
      await screen.findByTestId("llm-privacy-banner"),
    ).toBeInTheDocument();
  });

  it("displays the live Backfill progress banner when backfill:progress events arrive", async () => {
    let emitBackfill: ((p: import("../../types/ipc").BackfillProgress) => void) | null = null;
    vi.spyOn(tauriApi, "onBackfillProgress").mockImplementation(async (handler) => {
      emitBackfill = handler;
      return () => {};
    });

    render(<DashboardApp initialTab="analytics" />);
    await screen.findByTestId("kpi-total-sessions");

    expect(emitBackfill).not.toBeNull();
    act(() => {
      emitBackfill!({
        scanned_files: 12,
        total_files: 20,
        imported_sessions: 9,
        in_progress: true,
        current_agent: "claude_code",
      });
    });

    const banner = await screen.findByTestId("backfill-banner");
    expect(banner).toHaveTextContent("12/20");
    expect(banner).toHaveTextContent("60%");
    expect(banner).toHaveTextContent("已导入 9 会话");
    expect(banner).toHaveTextContent("Claude Code");
  });

  it("prioritizes explicit #dashboard hash over ?view=hud query param", async () => {
    window.history.replaceState({}, "", "/?view=hud#dashboard/history?session=hist_sess_04");
    render(<App />);

    await waitFor(() => {
      expect(document.documentElement.classList.contains("hud-window")).toBe(
        false,
      );
    });
    expect(await screen.findByTestId("trace-session-title")).toHaveTextContent(
      "修复 Stripe Webhook 签名重放窗口边界 Bug",
    );
  });
});
