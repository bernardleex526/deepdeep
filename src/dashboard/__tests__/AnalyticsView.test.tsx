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
import { AnalyticsView } from "../AnalyticsView";

describe("AnalyticsView", () => {
  beforeEach(() => {
    resetBrowserDemoEngine();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    resetBrowserDemoEngine();
  });

  it("renders KPI summary cards, stage breakdown, slowest commands leaderboard, and accuracy trend SVG", async () => {
    render(<AnalyticsView />);

    await waitFor(() => {
      expect(screen.getByTestId("kpi-total-sessions")).toHaveTextContent("8");
    });

    expect(screen.getByTestId("kpi-total-turns")).toHaveTextContent("8");
    expect(screen.getByTestId("kpi-avg-turn-duration")).not.toHaveTextContent(
      "—",
    );
    expect(screen.getByTestId("kpi-mae")).toHaveTextContent(/s$/);
    expect(screen.getByTestId("kpi-p80-coverage")).toHaveTextContent(/%$/);
    expect(screen.getByText(/健康目标区间/)).toBeInTheDocument();

    // Stage breakdown labels
    expect(screen.getByText("Exploring")).toBeInTheDocument();
    expect(screen.getByText("Planning")).toBeInTheDocument();
    expect(screen.getByText("Coding")).toBeInTheDocument();
    expect(screen.getByText("Verifying")).toBeInTheDocument();
    expect(screen.getByText("Summarizing")).toBeInTheDocument();
    expect(screen.getByText("ExplicitStep")).toBeInTheDocument();

    // Slowest commands leaderboard
    expect(screen.getByText("cargo test")).toBeInTheDocument();
    expect(screen.getByText("pytest")).toBeInTheDocument();

    // Accuracy trend SVG chart
    expect(
      screen.getByRole("img", { name: /ETA 预测准确度与 P80 覆盖率趋势图/ }),
    ).toBeInTheDocument();
  });

  it("re-queries analytics when repo, agent, or time range filter changes", async () => {
    const spy = vi.spyOn(tauriApi, "getAnalytics");
    render(<AnalyticsView />);

    await waitFor(() => {
      expect(screen.getByTestId("kpi-total-sessions")).toHaveTextContent("8");
    });

    const repoSelect = screen.getByLabelText("按项目筛选");
    fireEvent.change(repoSelect, {
      target: { value: "github.com/bernardleex526/deepdeep" },
    });

    await waitFor(() => {
      expect(spy).toHaveBeenCalledWith(
        expect.objectContaining({
          repo_id: "github.com/bernardleex526/deepdeep",
        }),
      );
    });

    await waitFor(() => {
      expect(screen.getByTestId("kpi-total-sessions")).toHaveTextContent("4");
    });
    expect(screen.queryByText("pytest")).not.toBeInTheDocument();
    expect(screen.getByText("cargo test")).toBeInTheDocument();

    // Click 7 天 time range pill
    fireEvent.click(screen.getByRole("button", { name: "7 天" }));
    await waitFor(() => {
      expect(spy).toHaveBeenCalledWith(
        expect.objectContaining({
          days: 7,
          repo_id: "github.com/bernardleex526/deepdeep",
        }),
      );
    });
  });

  it("triggers retrainBaseline and displays status toast with summary counts", async () => {
    const retrainSpy = vi.spyOn(tauriApi, "retrainBaseline");
    render(<AnalyticsView />);

    await waitFor(() => {
      expect(screen.getByTestId("kpi-total-sessions")).toHaveTextContent("8");
    });

    const retrainBtn = screen.getByRole("button", { name: /重新训练本地基线/ });
    fireEvent.click(retrainBtn);

    await waitFor(() => {
      expect(retrainSpy).toHaveBeenCalledTimes(1);
    });

    const toast = await screen.findByRole("status");
    expect(toast).toHaveTextContent("本地基线重训完成");
    expect(toast).toHaveTextContent("28");
    expect(toast).toHaveTextContent("14");
  });

  it("preserves { custom: string } wire shape when selecting a custom agent", async () => {
    const baseReport = await tauriApi.getAnalytics({});
    const customAgent = { custom: "my_custom_agent" } as const;
    const spy = vi.spyOn(tauriApi, "getAnalytics").mockResolvedValue({
      ...baseReport,
      available_agents: [...baseReport.available_agents, customAgent],
    });

    render(<AnalyticsView />);
    const agentSelect = await screen.findByLabelText("按 Agent 筛选");
    await screen.findByRole("option", { name: "my_custom_agent" });

    fireEvent.change(agentSelect, { target: { value: "my_custom_agent" } });
    await waitFor(() => {
      expect(spy).toHaveBeenCalledWith(
        expect.objectContaining({
          agent: { custom: "my_custom_agent" },
        }),
      );
    });
  });
});
