import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  configureChime,
  getChimeConfig,
  isAudioSupported,
  playChime,
  resetAudioContext,
  type ChimeKind,
} from "./chime";

interface MockOscillator {
  type: OscillatorType;
  frequency: {
    setValueAtTime: ReturnType<typeof vi.fn>;
    exponentialRampToValueAtTime: ReturnType<typeof vi.fn>;
  };
  connect: ReturnType<typeof vi.fn>;
  start: ReturnType<typeof vi.fn>;
  stop: ReturnType<typeof vi.fn>;
}

interface MockGainNode {
  gain: {
    setValueAtTime: ReturnType<typeof vi.fn>;
    linearRampToValueAtTime: ReturnType<typeof vi.fn>;
    exponentialRampToValueAtTime: ReturnType<typeof vi.fn>;
  };
  connect: ReturnType<typeof vi.fn>;
}

function createMockAudioContext(state: AudioContextState = "running") {
  const oscillators: MockOscillator[] = [];
  const gains: MockGainNode[] = [];
  const resume = vi.fn().mockResolvedValue(undefined);
  const close = vi.fn().mockResolvedValue(undefined);

  const instance = {
    state,
    currentTime: 1.25,
    destination: { kind: "destination" },
    resume,
    close,
    createOscillator: vi.fn(() => {
      const osc: MockOscillator = {
        type: "sine",
        frequency: {
          setValueAtTime: vi.fn(),
          exponentialRampToValueAtTime: vi.fn(),
        },
        connect: vi.fn(),
        start: vi.fn(),
        stop: vi.fn(),
      };
      oscillators.push(osc);
      return osc;
    }),
    createGain: vi.fn(() => {
      const gain: MockGainNode = {
        gain: {
          setValueAtTime: vi.fn(),
          linearRampToValueAtTime: vi.fn(),
          exponentialRampToValueAtTime: vi.fn(),
        },
        connect: vi.fn(),
      };
      gains.push(gain);
      return gain;
    }),
    createBiquadFilter: vi.fn(() => ({
      type: "lowpass",
      frequency: { setValueAtTime: vi.fn() },
      Q: { setValueAtTime: vi.fn() },
      connect: vi.fn(),
    })),
  };

  return { instance, oscillators, gains, resume, close };
}

describe("audio/chime", () => {
  const originalAudioContext = (globalThis as Record<string, unknown>)
    .AudioContext;
  const originalWebkitAudioContext = (globalThis as Record<string, unknown>)
    .webkitAudioContext;

  beforeEach(() => {
    resetAudioContext();
    delete (globalThis as Record<string, unknown>).AudioContext;
    delete (globalThis as Record<string, unknown>).webkitAudioContext;
  });

  afterEach(() => {
    resetAudioContext();
    if (originalAudioContext !== undefined) {
      (globalThis as Record<string, unknown>).AudioContext =
        originalAudioContext;
    } else {
      delete (globalThis as Record<string, unknown>).AudioContext;
    }
    if (originalWebkitAudioContext !== undefined) {
      (globalThis as Record<string, unknown>).webkitAudioContext =
        originalWebkitAudioContext;
    } else {
      delete (globalThis as Record<string, unknown>).webkitAudioContext;
    }
  });

  it("safely no-ops when AudioContext is unavailable", () => {
    expect(isAudioSupported()).toBe(false);
    const kinds: ChimeKind[] = [
      "done",
      "waiting_approval",
      "stalled",
      "retrying",
      "poke",
    ];
    for (const kind of kinds) {
      expect(() => playChime(kind)).not.toThrow();
      expect(playChime(kind)).toBe(false);
    }
  });

  it("clamps volume and updates mute config cleanly", () => {
    expect(getChimeConfig()).toEqual({ muted: false, volume: 0.6 });
    expect(configureChime({ volume: 2.5, muted: true })).toEqual({
      muted: true,
      volume: 1,
    });
    expect(configureChime({ volume: -0.4 })).toEqual({
      muted: true,
      volume: 0,
    });
    expect(configureChime({ volume: Number.NaN, muted: false })).toEqual({
      muted: false,
      volume: 0.6,
    });
  });

  it("synthesizes all 5 chime kinds when AudioContext is available", () => {
    const mock = createMockAudioContext("suspended");
    (globalThis as Record<string, unknown>).AudioContext = vi.fn(
      () => mock.instance,
    );

    expect(isAudioSupported()).toBe(true);

    const kinds: ChimeKind[] = [
      "done",
      "waiting_approval",
      "stalled",
      "retrying",
      "poke",
    ];
    for (const kind of kinds) {
      const beforeCount = mock.oscillators.length;
      const played = playChime(kind);
      expect(played).toBe(true);
      expect(mock.oscillators.length).toBeGreaterThan(beforeCount);
    }

    expect(mock.resume).toHaveBeenCalled();
    for (const osc of mock.oscillators) {
      expect(osc.start).toHaveBeenCalledTimes(1);
      expect(osc.stop).toHaveBeenCalledTimes(1);
    }
  });

  it("respects global mute, per-call mute, and zero volume", () => {
    const mock = createMockAudioContext("running");
    (globalThis as Record<string, unknown>).AudioContext = vi.fn(
      () => mock.instance,
    );

    configureChime({ muted: true });
    expect(playChime("done")).toBe(false);
    expect(mock.oscillators).toHaveLength(0);

    // Per-call override can unmute explicitly
    expect(playChime("poke", { muted: false, volume: 0.5 })).toBe(true);
    expect(mock.oscillators.length).toBeGreaterThan(0);

    const countAfterPoke = mock.oscillators.length;
    configureChime({ muted: false, volume: 0 });
    expect(playChime("retrying")).toBe(false);
    expect(mock.oscillators).toHaveLength(countAfterPoke);
  });

  it("never throws if AudioContext constructor fails", () => {
    (globalThis as Record<string, unknown>).AudioContext = vi.fn(() => {
      throw new Error("Audio device locked");
    });

    expect(() => playChime("waiting_approval")).not.toThrow();
    expect(playChime("waiting_approval")).toBe(false);
  });
});
