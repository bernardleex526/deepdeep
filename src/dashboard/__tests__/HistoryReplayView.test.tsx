import "@testing-library/jest-dom/vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as tauriApi from "../../api/tauri";
import { resetBrowserDemoEngine } from "../../api/tauri";
import { HistoryReplayView } from "../HistoryReplayView";

describe("HistoryReplayView", () => {
  beforeEach(() => {
    resetBrowserDemoEngine();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    resetBrowserDemoEngine();
  });

  it("loads paginated archived sessions and automatically fetches trace for the first session", async () => {
    const traceSpy = vi.spyOn(tauriApi, "getSessionTrace");
    render(<HistoryReplayView />);

    await waitFor(() => {
      expect(screen.getByTestId("trace-session-title")).toBeInTheDocument();
    });

    expect(traceSpy).toHaveBeenCalled();
    expect(screen.getByText(/轮次拆解/)).toBeInTheDocument();
    expect(screen.getByText(/阶段时间轴/)).toBeInTheDocument();
    expect(screen.getByText(/预测快照对比/)).toBeInTheDocument();
    expect(screen.getByText(/完整本地事件轨迹/)).toBeInTheDocument();
  });

  it("loads the selected session trace when clicking a session card and expands redacted event payload", async () => {
    const traceSpy = vi.spyOn(tauriApi, "getSessionTrace");
    render(<HistoryReplayView />);

    const targetCard = await screen.findByTestId("session-item-hist_sess_04");
    fireEvent.click(targetCard);

    await waitFor(() => {
      expect(traceSpy).toHaveBeenCalledWith("hist_sess_04");
    });

    await waitFor(() => {
      expect(screen.getByTestId("trace-session-title")).toHaveTextContent(
        "修复 Stripe Webhook 签名重放窗口边界 Bug",
      );
    });

    // Shows retry badge & archetype
    expect(screen.getByText("缺陷修复")).toBeInTheDocument();
    expect(screen.getByText("重试 2 轮")).toBeInTheDocument();

    // Expand first redacted JSON payload
    const jsonButtons = screen.getAllByRole("button", { name: /脱敏 JSON/ });
    expect(jsonButtons.length).toBeGreaterThan(0);
    fireEvent.click(jsonButtons[0]);

    expect(screen.getByText(/"branch": "fix\/webhook-sig"/)).toBeInTheDocument();
  });

  it("filters archived sessions by search keyword", async () => {
    render(<HistoryReplayView />);

    await screen.findByTestId("session-item-hist_sess_01");

    const searchInput = screen.getByLabelText("搜索历史会话");
    fireEvent.change(searchInput, { target: { value: "SQLite" } });

    await waitFor(() => {
      expect(screen.getByTestId("session-item-hist_sess_07")).toBeInTheDocument();
    });
    expect(
      screen.queryByTestId("session-item-hist_sess_04"),
    ).not.toBeInTheDocument();
  });
});
