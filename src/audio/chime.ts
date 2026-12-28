/**
 * DeepDeep Web Audio Synthesizer
 *
 * Zero-dependency water-bubble & soft whale-chime synthesizer for HUD alerts
 * and mascot micro-interactions. Gracefully no-ops in headless / test
 * environments where Web Audio API is unavailable.
 */

export type ChimeKind =
  | "done"
  | "waiting_approval"
  | "stalled"
  | "retrying"
  | "poke";

export interface ChimeConfig {
  muted: boolean;
  /** Master volume in [0, 1]. Default: 0.6 */
  volume: number;
}

export interface ChimeOptions {
  muted?: boolean;
  volume?: number;
}

type AudioContextCtor = new () => AudioContext;

const DEFAULT_CONFIG: ChimeConfig = {
  muted: false,
  volume: 0.6,
};

let currentConfig: ChimeConfig = { ...DEFAULT_CONFIG };
let sharedAudioContext: AudioContext | null = null;

function clampVolume(value: number): number {
  if (!Number.isFinite(value)) return DEFAULT_CONFIG.volume;
  return Math.max(0, Math.min(1, value));
}

function resolveAudioContextCtor(): AudioContextCtor | null {
  if (typeof globalThis === "undefined") return null;
  const g = globalThis as unknown as {
    AudioContext?: AudioContextCtor;
    webkitAudioContext?: AudioContextCtor;
  };
  return g.AudioContext ?? g.webkitAudioContext ?? null;
}

function getOrCreateAudioContext(): AudioContext | null {
  const Ctor = resolveAudioContextCtor();
  if (!Ctor) return null;

  if (sharedAudioContext && sharedAudioContext.state !== "closed") {
    return sharedAudioContext;
  }

  try {
    sharedAudioContext = new Ctor();
    return sharedAudioContext;
  } catch {
    return null;
  }
}

/** Returns true if a Web Audio API AudioContext constructor exists in this runtime. */
export function isAudioSupported(): boolean {
  return resolveAudioContextCtor() !== null;
}

/** Updates global chime configuration (mute state & default volume). */
export function configureChime(patch: Partial<ChimeConfig>): ChimeConfig {
  currentConfig = {
    muted: patch.muted !== undefined ? Boolean(patch.muted) : currentConfig.muted,
    volume:
      patch.volume !== undefined
        ? clampVolume(patch.volume)
        : currentConfig.volume,
  };
  return { ...currentConfig };
}

/** Returns a shallow copy of the active global chime configuration. */
export function getChimeConfig(): ChimeConfig {
  return { ...currentConfig };
}

/** Closes and clears the cached AudioContext (useful for cleanup and unit tests). */
export function resetAudioContext(): void {
  if (sharedAudioContext) {
    try {
      if (sharedAudioContext.state !== "closed") {
        void sharedAudioContext.close().catch(() => {});
      }
    } catch {
      // Ignore close failures in mocked environments
    }
    sharedAudioContext = null;
  }
  currentConfig = { ...DEFAULT_CONFIG };
}

interface ToneSpec {
  startOffset: number;
  duration: number;
  startFreq: number;
  endFreq?: number;
  type?: OscillatorType;
  peakGain: number;
  attack?: number;
}

function scheduleTone(
  ctx: AudioContext,
  destination: AudioNode,
  now: number,
  spec: ToneSpec,
): void {
  const osc = ctx.createOscillator();
  const gain = ctx.createGain();

  const start = now + spec.startOffset;
  const end = start + spec.duration;
  const attack = Math.min(spec.attack ?? 0.015, spec.duration * 0.45);

  osc.type = spec.type ?? "sine";
  osc.frequency.setValueAtTime(Math.max(20, spec.startFreq), start);
  if (spec.endFreq !== undefined && spec.endFreq !== spec.startFreq) {
    osc.frequency.exponentialRampToValueAtTime(
      Math.max(20, spec.endFreq),
      end,
    );
  }

  gain.gain.setValueAtTime(0.0001, start);
  gain.gain.linearRampToValueAtTime(Math.max(0.0001, spec.peakGain), start + attack);
  gain.gain.exponentialRampToValueAtTime(0.0001, end);

  osc.connect(gain);
  gain.connect(destination);

  osc.start(start);
  osc.stop(end + 0.015);
}

function synthesizeKind(
  ctx: AudioContext,
  master: GainNode,
  now: number,
  kind: ChimeKind,
): void {
  switch (kind) {
    case "done": {
      // Sparkling rising ocean chime (C5 -> E5 -> G5 -> C6) + subtle bubble shimmer
      const notes: ToneSpec[] = [
        { startOffset: 0.0, duration: 0.2, startFreq: 523.25, type: "sine", peakGain: 0.45 },
        { startOffset: 0.085, duration: 0.22, startFreq: 659.25, type: "sine", peakGain: 0.45 },
        { startOffset: 0.17, duration: 0.26, startFreq: 783.99, type: "triangle", peakGain: 0.32 },
        { startOffset: 0.255, duration: 0.34, startFreq: 1046.5, type: "sine", peakGain: 0.42 },
        {
          startOffset: 0.26,
          duration: 0.14,
          startFreq: 680,
          endFreq: 1320,
          type: "sine",
          peakGain: 0.16,
          attack: 0.01,
        },
      ];
      for (const n of notes) scheduleTone(ctx, master, now, n);
      break;
    }

    case "waiting_approval": {
      // Gentle two-note whale sonar knock (A4 -> D5) with soft bell overtone
      const notes: ToneSpec[] = [
        {
          startOffset: 0.0,
          duration: 0.22,
          startFreq: 440,
          endFreq: 466.16,
          type: "sine",
          peakGain: 0.5,
          attack: 0.012,
        },
        {
          startOffset: 0.0,
          duration: 0.16,
          startFreq: 880,
          type: "triangle",
          peakGain: 0.14,
        },
        {
          startOffset: 0.18,
          duration: 0.32,
          startFreq: 587.33,
          endFreq: 622.25,
          type: "sine",
          peakGain: 0.52,
          attack: 0.012,
        },
        {
          startOffset: 0.18,
          duration: 0.22,
          startFreq: 1174.66,
          type: "sine",
          peakGain: 0.14,
        },
      ];
      for (const n of notes) scheduleTone(ctx, master, now, n);
      break;
    }

    case "stalled": {
      // Soft underwater whale sigh descending (E4 -> B3)
      const notes: ToneSpec[] = [
        {
          startOffset: 0.0,
          duration: 0.3,
          startFreq: 329.63,
          endFreq: 277.18,
          type: "sine",
          peakGain: 0.45,
          attack: 0.03,
        },
        {
          startOffset: 0.24,
          duration: 0.38,
          startFreq: 261.63,
          endFreq: 220.0,
          type: "sine",
          peakGain: 0.4,
          attack: 0.04,
        },
      ];
      for (const n of notes) scheduleTone(ctx, master, now, n);
      break;
    }

    case "retrying": {
      // Double underwater water-bubble pops
      const notes: ToneSpec[] = [
        {
          startOffset: 0.0,
          duration: 0.13,
          startFreq: 310,
          endFreq: 590,
          type: "sine",
          peakGain: 0.46,
          attack: 0.008,
        },
        {
          startOffset: 0.14,
          duration: 0.15,
          startFreq: 370,
          endFreq: 680,
          type: "sine",
          peakGain: 0.48,
          attack: 0.008,
        },
      ];
      for (const n of notes) scheduleTone(ctx, master, now, n);
      break;
    }

    case "poke": {
      // Cute quick droplet pop for poking the whale-girl mascot
      const notes: ToneSpec[] = [
        {
          startOffset: 0.0,
          duration: 0.11,
          startFreq: 420,
          endFreq: 940,
          type: "sine",
          peakGain: 0.44,
          attack: 0.006,
        },
        {
          startOffset: 0.055,
          duration: 0.1,
          startFreq: 760,
          endFreq: 1180,
          type: "triangle",
          peakGain: 0.18,
          attack: 0.008,
        },
      ];
      for (const n of notes) scheduleTone(ctx, master, now, n);
      break;
    }
  }
}

/**
 * Plays a synthesized aquatic chime sound.
 *
 * Returns `true` if audio nodes were scheduled, or `false` when muted,
 * zero-volume, or running without Web Audio API support. Never throws.
 */
export function playChime(kind: ChimeKind, options?: ChimeOptions): boolean {
  const muted = options?.muted ?? currentConfig.muted;
  const volume = clampVolume(options?.volume ?? currentConfig.volume);

  if (muted || volume <= 0) {
    return false;
  }

  const ctx = getOrCreateAudioContext();
  if (!ctx) {
    return false;
  }

  try {
    if (ctx.state === "suspended" && typeof ctx.resume === "function") {
      void ctx.resume().catch(() => {});
    }

    const master = ctx.createGain();
    // Keep synthesized output pleasantly soft even at volume = 1.0
    const masterGain = volume * 0.38;
    const now = ctx.currentTime;
    master.gain.setValueAtTime(masterGain, now);

    // Optional soft lowpass filter to give an underwater warmth when supported
    if (typeof ctx.createBiquadFilter === "function") {
      const filter = ctx.createBiquadFilter();
      filter.type = "lowpass";
      filter.frequency.setValueAtTime(2800, now);
      filter.Q.setValueAtTime(1.2, now);
      master.connect(filter);
      filter.connect(ctx.destination);
    } else {
      master.connect(ctx.destination);
    }

    synthesizeKind(ctx, master, now, kind);
    return true;
  } catch {
    return false;
  }
}

/**
 * Plays a custom skin-pack SFX audio URL if Audio is available, otherwise
 * returns false without throwing.
 */
export async function playCustomSfx(
  src: string,
  options?: ChimeOptions,
): Promise<boolean> {
  const muted = options?.muted ?? currentConfig.muted;
  const volume = clampVolume(options?.volume ?? currentConfig.volume);

  if (muted || volume <= 0 || !src) {
    return false;
  }
  if (typeof Audio === "undefined") {
    return false;
  }

  try {
    const audio = new Audio(src);
    audio.volume = volume;
    await audio.play();
    return true;
  } catch {
    return false;
  }
}
