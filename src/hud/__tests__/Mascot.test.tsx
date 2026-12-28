import "@testing-library/jest-dom/vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { DEFAULT_WHALE_SKIN } from "../../api/tauri";
import type { MascotState, SkinManifest } from "../../types/ipc";
import { DefaultWhaleSvg } from "../mascot/DefaultWhaleSvg";
import { MascotRenderer } from "../mascot/MascotRenderer";

const ALL_MASCOT_STATES: MascotState[] = [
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

describe("hud/mascot/DefaultWhaleSvg", () => {
  afterEach(() => {
    cleanup();
  });

  it("renders all 8 core + 3 micro-interaction states with state metadata", () => {
    for (const state of ALL_MASCOT_STATES) {
      const { container, unmount } = render(
        <DefaultWhaleSvg state={state} size={72} />,
      );
      const svg = container.querySelector("svg");
      expect(svg).toBeInTheDocument();
      expect(svg).toHaveAttribute("data-mascot-state", state);
      expect(svg).toHaveAttribute("data-hud-paused", "false");

      if (state === "exploring") {
        expect(container.querySelector('[data-prop="glasses"]')).toBeInTheDocument();
      }
      if (state === "verifying") {
        expect(container.querySelector('[data-prop="goggles"]')).toBeInTheDocument();
      }
      unmount();
    }
  });

  it("sets data-hud-paused=true when paused prop is enabled", () => {
    const { container } = render(
      <DefaultWhaleSvg state="coding" size={64} paused />,
    );
    const svg = container.querySelector("svg");
    expect(svg).toHaveAttribute("data-hud-paused", "true");
  });
});

describe("hud/mascot/MascotRenderer", () => {
  afterEach(() => {
    cleanup();
  });

  it("renders built-in DefaultWhaleSvg for svg-rig / svg_rig manifests", () => {
    const builtinSkin: SkinManifest = {
      ...DEFAULT_WHALE_SKIN,
      states: {
        ...DEFAULT_WHALE_SKIN.states,
        coding: {
          type: "svg_rig",
          src: "builtin:default-whale/coding",
          loop: true,
        },
      },
    };

    const { container } = render(
      <MascotRenderer state="coding" manifest={builtinSkin} size={72} />,
    );
    const root = container.firstElementChild;
    expect(root).toHaveAttribute("data-renderer-type", "svg-rig");
    expect(container.querySelector('svg[data-mascot-state="coding"]')).toBeInTheDocument();
  });

  it("renders CSS stepped spritesheet animation and pauses when paused=true", () => {
    const spriteSkin: SkinManifest = {
      ...DEFAULT_WHALE_SKIN,
      id: "sprite-pack",
      renderer: "mixed",
      states: {
        exploring: {
          type: "spritesheet",
          src: "/assets/exploring.png",
          frame_width: 128,
          frame_height: 128,
          frames: 8,
          fps: 10,
          loop: true,
        },
        idle_sleep: {
          type: "svg-rig",
          loop: true,
        },
      },
      fallback_state: "idle_sleep",
    };

    const { container } = render(
      <MascotRenderer state="exploring" manifest={spriteSkin} size={64} paused />,
    );
    const root = container.firstElementChild;
    expect(root).toHaveAttribute("data-renderer-type", "spritesheet");
    expect(root).toHaveAttribute("data-hud-paused", "true");

    const spriteEl = container.querySelector('[data-spritesheet-frames="8"]') as HTMLElement;
    expect(spriteEl).toBeInTheDocument();
    expect(spriteEl.style.animationTimingFunction).toBe("steps(8)");
    expect(spriteEl.style.animationPlayState).toBe("paused");
  });

  it("falls back to fallback_state when a state is missing and to DefaultWhaleSvg on image error", () => {
    const partialSkin: SkinManifest = {
      ...DEFAULT_WHALE_SKIN,
      id: "partial-webp",
      renderer: "webp",
      states: {
        idle_sleep: {
          type: "webp",
          src: "/assets/idle.webp",
          loop: true,
        },
      },
      fallback_state: "idle_sleep",
    };

    // Requesting `coding` (missing) falls back to `idle_sleep` webp
    const { container } = render(
      <MascotRenderer state="coding" manifest={partialSkin} size={72} />,
    );
    expect(container.firstElementChild).toHaveAttribute("data-renderer-type", "webp");

    const img = container.querySelector("img");
    expect(img).toBeInTheDocument();

    // Simulating broken image gracefully falls back to DefaultWhaleSvg
    fireEvent.error(img!);
    expect(container.firstElementChild).toHaveAttribute("data-renderer-type", "svg-rig");
    expect(container.querySelector("svg")).toBeInTheDocument();
  });

  it("positions non-looping spritesheets onto the final frame instead of blank off-canvas", () => {
    const oneShotSkin: SkinManifest = {
      ...DEFAULT_WHALE_SKIN,
      id: "oneshot-pack",
      renderer: "spritesheet",
      states: {
        poked: {
          type: "spritesheet",
          src: "/assets/poked.png",
          frame_width: 64,
          frame_height: 64,
          frames: 4,
          fps: 8,
          loop: false,
        },
        idle_sleep: {
          type: "svg-rig",
          loop: true,
        },
      },
      fallback_state: "idle_sleep",
    };

    const { container } = render(
      <MascotRenderer state="poked" manifest={oneShotSkin} size={64} />,
    );
    const spriteEl = container.querySelector('[data-spritesheet-frames="4"]') as HTMLElement;
    expect(spriteEl).toBeInTheDocument();
    expect(spriteEl.style.animationTimingFunction).toBe("steps(3)");
    expect(spriteEl.style.animationDuration).toBe("0.375s");
    expect(spriteEl.style.animationIterationCount).toBe("1");
    expect(spriteEl.style.animationFillMode).toBe("forwards");
    expect(spriteEl.style.getPropertyValue("--dd-sprite-end")).toBe("-192px");
  });

  it("converts leading-slash filesystem paths via convertFileSrc in Tauri runtime while preserving explicit URI schemes", async () => {
    const { resolveAssetSrc } = await import("../mascot/MascotRenderer");
    const win = window as unknown as Record<string, unknown>;
    const prev = win.__TAURI_INTERNALS__;
    win.__TAURI_INTERNALS__ = {
      convertFileSrc: (filePath: string) =>
        `asset://localhost/${encodeURIComponent(filePath)}`,
    };
    try {
      expect(resolveAssetSrc("/home/user/skins/whale/idle.webp")).toContain(
        "asset://localhost/",
      );
      expect(resolveAssetSrc("https://example.com/a.webp")).toBe(
        "https://example.com/a.webp",
      );
      expect(resolveAssetSrc("asset://localhost/already.webp")).toBe(
        "asset://localhost/already.webp",
      );
      expect(resolveAssetSrc("tauri://localhost/foo.wav")).toBe(
        "tauri://localhost/foo.wav",
      );
    } finally {
      if (prev === undefined) {
        delete win.__TAURI_INTERNALS__;
      } else {
        win.__TAURI_INTERNALS__ = prev;
      }
    }
  });
});
