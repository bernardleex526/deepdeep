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
import * as chimeModule from "../../audio/chime";
import { SettingsView } from "../SettingsView";

describe("SettingsView", () => {
  beforeEach(() => {
    resetBrowserDemoEngine();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    resetBrowserDemoEngine();
  });

  it("installs and uninstalls hooks with backup path feedback and displays local HTTP ingest endpoint", async () => {
    const installSpy = vi.spyOn(tauriApi, "installHooks");
    const uninstallSpy = vi.spyOn(tauriApi, "uninstallHooks");

    render(<SettingsView />);

    const installCodexBtn = await screen.findByTestId("install-hook-codex");
    fireEvent.click(installCodexBtn);

    await waitFor(() => {
      expect(installSpy).toHaveBeenCalledWith("codex");
    });

    const feedback = await screen.findByTestId("hook-feedback-codex");
    expect(feedback).toHaveTextContent("~/.codex/config.toml.deepdeep.bak");

    fireEvent.click(screen.getByTestId("uninstall-hook-codex"));
    await waitFor(() => {
      expect(uninstallSpy).toHaveBeenCalledWith("codex");
    });

    expect(
      screen.getByText(/POST http:\/\/127\.0\.0\.1:47821\/v1\/events/),
    ).toBeInTheDocument();
  });

  it("shows explicit LLM privacy notice banner and defaults LLM semantic assist to OFF", async () => {
    render(<SettingsView />);

    const banner = await screen.findByTestId("llm-privacy-banner");
    expect(banner).toHaveTextContent("默认 100% 离线零费用");
    expect(banner).toHaveTextContent("推荐优先使用本地 Ollama");
    expect(banner).toHaveTextContent("绝不上传历史库");

    const llmSwitch = screen.getByRole("switch", {
      name: /启用轻量 LLM \/ Ollama 语义辅助/,
    });
    expect(llmSwitch).toHaveAttribute("aria-checked", "false");

    fireEvent.click(llmSwitch);
    await waitFor(() => {
      expect(llmSwitch).toHaveAttribute("aria-checked", "true");
    });
  });

  it("switches active skin pack and triggers chime preview, archive export, and demo scenario switch", async () => {
    const setSkinSpy = vi.spyOn(tauriApi, "setActiveSkin");
    const playChimeSpy = vi.spyOn(chimeModule, "playChime");
    const exportSpy = vi.spyOn(tauriApi, "exportArchive");
    const demoSpy = vi.spyOn(tauriApi, "setDemoMode");

    render(<SettingsView />);

    const coralBtn = await screen.findByTestId(
      "select-skin-coral-aurora-whale",
    );
    expect(coralBtn).toHaveTextContent("切换此皮肤");
    fireEvent.click(coralBtn);

    await waitFor(() => {
      expect(setSkinSpy).toHaveBeenCalledWith("coral-aurora-whale");
    });
    await waitFor(() => {
      expect(
        screen.getByTestId("select-skin-coral-aurora-whale"),
      ).toHaveTextContent("当前使用中");
    });

    // Import custom skin pack
    const importSkinSpy = vi.spyOn(tauriApi, "importSkinPack");
    fireEvent.change(screen.getByLabelText("皮肤包路径"), {
      target: { value: "/tmp/abyss-star.ddskin" },
    });
    fireEvent.click(screen.getByRole("button", { name: /导入 \.ddskin/ }));
    await waitFor(() => {
      expect(importSkinSpy).toHaveBeenCalledWith("/tmp/abyss-star.ddskin");
    });
    expect(
      await screen.findByTestId("skin-card-abyss-star"),
    ).toBeInTheDocument();

    // Test chime button
    fireEvent.click(screen.getByRole("button", { name: /试听提示音/ }));
    expect(playChimeSpy).toHaveBeenCalledWith(
      "done",
      expect.objectContaining({ muted: false }),
    );

    // Export and import local archive
    const importArchiveSpy = vi.spyOn(tauriApi, "importArchive");
    fireEvent.click(screen.getByRole("button", { name: /导出本地归档/ }));
    await waitFor(() => {
      expect(exportSpy).toHaveBeenCalledTimes(1);
    });
    fireEvent.click(screen.getByRole("button", { name: /导入本地归档/ }));
    await waitFor(() => {
      expect(importArchiveSpy).toHaveBeenCalledTimes(1);
    });

    // Switch demo scenario
    fireEvent.click(screen.getByTestId("demo-scenario-retry_overrun"));
    await waitFor(() => {
      expect(demoSpy).toHaveBeenCalledWith(true, "retry_overrun");
    });
  });

  it("allows editing numeric/text inputs via local drafts, validates empty paths, and copies DESIGN.md 3.2 curl payload", async () => {
    const updateSpy = vi.spyOn(tauriApi, "updateSettings");
    const importSkinSpy = vi.spyOn(tauriApi, "importSkinPack");
    const writeTextMock = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    render(<SettingsView />);

    // Empty skin path shows validation alert and does not call importSkinPack
    const importSkinBtn = await screen.findByRole("button", {
      name: /导入 \.ddskin/,
    });
    fireEvent.click(importSkinBtn);
    expect(await screen.findByRole("alert")).toHaveTextContent("皮肤包路径");
    expect(importSkinSpy).not.toHaveBeenCalled();

    // Numeric http_port draft allows intermediate empty/partial input and commits on blur
    const portInput = screen.getByLabelText("端口") as HTMLInputElement;
    fireEvent.change(portInput, { target: { value: "" } });
    expect(portInput.value).toBe("");
    fireEvent.change(portInput, { target: { value: "48000" } });
    expect(updateSpy).not.toHaveBeenCalled();
    fireEvent.blur(portInput);
    await waitFor(() => {
      expect(updateSpy).toHaveBeenCalledWith({ http_port: 48000 });
    });

    // db_soft_limit_mb draft allows clearing and typing 1000
    const softLimitInput = screen.getByLabelText(
      "容量软上限 (MB)",
    ) as HTMLInputElement;
    fireEvent.change(softLimitInput, { target: { value: "1000" } });
    fireEvent.blur(softLimitInput);
    await waitFor(() => {
      expect(updateSpy).toHaveBeenCalledWith({
        privacy: { db_soft_limit_mb: 1000 },
      });
    });

    // Copied curl snippet matches DESIGN.md Section 3.2 nested payload schema
    fireEvent.click(screen.getByRole("button", { name: /复制 curl 示例/ }));
    await waitFor(() => {
      expect(writeTextMock).toHaveBeenCalledTimes(1);
    });
    const copied = String(writeTextMock.mock.calls[0][0]);
    expect(copied).toContain('"payload":{"tool_name":"Bash","command":"cargo test","title":"Running tests"}');
  });
});
