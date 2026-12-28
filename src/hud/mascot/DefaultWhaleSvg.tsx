/**
 * DefaultWhaleSvg — Original Q-Version Anime Whale-Girl Mascot ("深潜鲸鱼娘 / Deep-chan")
 *
 * Layered vector character rig conforming to DESIGN.md Section 8.1–8.2:
 * - Deep-sea blue gradient hair with twin whale-tail hairpins
 * - Crisp navy/white sailor collar with ocean-teal ribbon
 * - Expressive anime eyes with periodic blink, breathing torso, wagging whale tail
 * - Distinct visuals + GPU-composited (`transform`/`opacity`) animations for all
 *   8 core states + 3 micro-interaction states
 * - Honors `paused` (`data-hud-paused="true"`) & `prefers-reduced-motion`
 */

import { useId } from "react";
import type { MascotState } from "../../types/ipc";

export interface DefaultWhaleSvgProps {
  state: MascotState;
  size?: number;
  paused?: boolean;
  className?: string;
  title?: string;
}

const STATE_AURA: Record<MascotState, { color: string; opacity: number }> = {
  idle_sleep: { color: "#6366f1", opacity: 0.2 },
  exploring: { color: "#22d3ee", opacity: 0.34 },
  planning: { color: "#93c5fd", opacity: 0.32 },
  coding: { color: "#38bdf8", opacity: 0.36 },
  verifying: { color: "#34d399", opacity: 0.34 },
  waiting_approval: { color: "#f59e0b", opacity: 0.45 },
  retrying_stalled: { color: "#fb7185", opacity: 0.42 },
  celebrating: { color: "#7dd3fc", opacity: 0.46 },
  poked: { color: "#f472b6", opacity: 0.4 },
  dragging: { color: "#38bdf8", opacity: 0.34 },
  edge_peek: { color: "#22d3ee", opacity: 0.28 },
};

function getRootMotionClass(state: MascotState): string {
  switch (state) {
    case "celebrating":
    case "poked":
      return "animate-whale-jump";
    case "retrying_stalled":
      return "animate-whale-shake";
    case "dragging":
      return "animate-whale-dangle";
    case "waiting_approval":
      return "animate-whale-knock";
    case "coding":
    case "exploring":
    case "verifying":
      return "animate-whale-bob";
    case "idle_sleep":
    case "planning":
    case "edge_peek":
    default:
      return "animate-whale-breathe";
  }
}

export function DefaultWhaleSvg({
  state,
  size = 72,
  paused = false,
  className = "",
  title = "深潜鲸鱼娘",
}: DefaultWhaleSvgProps) {
  const uid = useId().replace(/:/g, "");
  const aura = STATE_AURA[state];
  const rootMotion = getRootMotionClass(state);

  const hairGradId = `dd-hair-${uid}`;
  const hairTipGradId = `dd-hairtip-${uid}`;
  const skinGradId = `dd-skin-${uid}`;
  const eyeGradId = `dd-eye-${uid}`;
  const tailGradId = `dd-tail-${uid}`;
  const auraGradId = `dd-aura-${uid}`;
  const beamGradId = `dd-beam-${uid}`;

  // Specialized compact peeking render when docked at screen edge
  if (state === "edge_peek") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 120 120"
        fill="none"
        xmlns="http://www.w3.org/2000/svg"
        role="img"
        aria-label={`${title} (${state})`}
        data-mascot-state={state}
        data-hud-paused={paused ? "true" : "false"}
        className={`select-none overflow-visible ${className}`}
      >
        <defs>
          <linearGradient id={hairGradId} x1="20" y1="18" x2="96" y2="105" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#0f2c67" />
            <stop offset="55%" stopColor="#1d6fd6" />
            <stop offset="100%" stopColor="#5ce1ff" />
          </linearGradient>
          <linearGradient id={skinGradId} x1="60" y1="42" x2="60" y2="108" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#fff5f0" />
            <stop offset="100%" stopColor="#ffdfd2" />
          </linearGradient>
          <radialGradient id={eyeGradId} cx="50%" cy="42%" r="58%">
            <stop offset="0%" stopColor="#bae6fd" />
            <stop offset="48%" stopColor="#0284c7" />
            <stop offset="100%" stopColor="#0c2654" />
          </radialGradient>
        </defs>

        <g className="animate-whale-breathe" style={{ transformOrigin: "60px 96px" }}>
          {/* Peeking rounded head emerging from bottom/edge rim */}
          <path
            d="M22 104 C20 58 34 32 60 32 C86 32 100 58 98 104 Z"
            fill={`url(#${hairGradId})`}
            stroke="#091a38"
            strokeWidth="2.8"
          />
          {/* Face peeking over edge */}
          <ellipse cx="60" cy="84" rx="28" ry="23" fill={`url(#${skinGradId})`} stroke="#091a38" strokeWidth="2.4" />
          {/* Cute bangs */}
          <path
            d="M31 74 C36 53 49 44 60 44 C71 44 84 53 89 74 C82 65 76 62 71 71 C66 60 55 59 50 71 C45 62 38 64 31 74 Z"
            fill={`url(#${hairGradId})`}
            stroke="#091a38"
            strokeWidth="2.3"
            strokeLinejoin="round"
          />
          {/* Signature mini whale-tail hairpin on left crown */}
          <path
            d="M34 45 C25 36 22 25 32 28 C37 30 39 36 42 39 C45 33 52 29 52 36 C52 42 44 46 39 46 Z"
            fill="#38bdf8"
            stroke="#091a38"
            strokeWidth="2.2"
            strokeLinejoin="round"
          />
          {/* Peeking curious eyes */}
          <g className="animate-whale-blink" style={{ transformOrigin: "60px 83px" }}>
            <ellipse cx="48" cy="83" rx="6.2" ry="7.4" fill={`url(#${eyeGradId})`} stroke="#091a38" strokeWidth="1.8" />
            <circle cx="46" cy="80" r="2.2" fill="#ffffff" />
            <circle cx="50.5" cy="86" r="1.1" fill="#e0f2fe" />
            <ellipse cx="72" cy="83" rx="6.2" ry="7.4" fill={`url(#${eyeGradId})`} stroke="#091a38" strokeWidth="1.8" />
            <circle cx="70" cy="80" r="2.2" fill="#ffffff" />
            <circle cx="74.5" cy="86" r="1.1" fill="#e0f2fe" />
          </g>
          {/* Rosy cheeks */}
          <ellipse cx="38" cy="91" rx="4.5" ry="2.4" fill="#fda4af" opacity="0.7" />
          <ellipse cx="82" cy="91" rx="4.5" ry="2.4" fill="#fda4af" opacity="0.7" />
          {/* Two little hands gripping the edge bar */}
          <ellipse cx="34" cy="104" rx="8" ry="5.5" fill="#fff2eb" stroke="#091a38" strokeWidth="2.2" />
          <ellipse cx="86" cy="104" rx="8" ry="5.5" fill="#fff2eb" stroke="#091a38" strokeWidth="2.2" />
          {/* Tiny floating curiosity bubble */}
          <circle cx="98" cy="40" r="4" fill="#bae6fd" opacity="0.8" className="animate-whale-bubble" />
        </g>
      </svg>
    );
  }

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 120 120"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      role="img"
      aria-label={`${title} (${state})`}
      data-mascot-state={state}
      data-hud-paused={paused ? "true" : "false"}
      className={`select-none overflow-visible ${className}`}
    >
      <defs>
        <radialGradient id={auraGradId} cx="50%" cy="54%" r="50%">
          <stop offset="0%" stopColor={aura.color} stopOpacity={aura.opacity} />
          <stop offset="70%" stopColor={aura.color} stopOpacity={aura.opacity * 0.25} />
          <stop offset="100%" stopColor={aura.color} stopOpacity="0" />
        </radialGradient>

        <linearGradient id={hairGradId} x1="25" y1="12" x2="95" y2="92" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#0d2557" />
          <stop offset="52%" stopColor="#1c64d1" />
          <stop offset="100%" stopColor="#4ad7ff" />
        </linearGradient>

        <linearGradient id={hairTipGradId} x1="60" y1="50" x2="60" y2="104" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#144aa8" />
          <stop offset="100%" stopColor="#38bdf8" />
        </linearGradient>

        <linearGradient id={skinGradId} x1="60" y1="34" x2="60" y2="86" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#fff6f2" />
          <stop offset="100%" stopColor="#ffe1d6" />
        </linearGradient>

        <radialGradient id={eyeGradId} cx="46%" cy="40%" r="60%">
          <stop offset="0%" stopColor="#e0f2fe" />
          <stop offset="40%" stopColor="#0ea5e9" />
          <stop offset="100%" stopColor="#0b2452" />
        </radialGradient>

        <linearGradient id={tailGradId} x1="75" y1="74" x2="112" y2="96" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#1653b8" />
          <stop offset="100%" stopColor="#38bdf8" />
        </linearGradient>

        <linearGradient id={beamGradId} x1="88" y1="76" x2="118" y2="54" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#67e8f9" stopOpacity="0.65" />
          <stop offset="100%" stopColor="#67e8f9" stopOpacity="0" />
        </linearGradient>
      </defs>

      {/* Layer 1: State-Tinted Ambient Bioluminescent Aura */}
      <g data-layer="aura">
        <circle
          cx="60"
          cy="64"
          r="50"
          fill={`url(#${auraGradId})`}
          className={state === "waiting_approval" ? "animate-approval-ring" : ""}
          style={{ transformOrigin: "60px 64px" }}
        />
      </g>

      <g className={rootMotion} style={{ transformOrigin: "60px 82px" }}>
        {/* Layer 2: Mini Wagging Whale Tail */}
        <g
          data-layer="tail"
          className={
            state === "coding" || state === "celebrating" || state === "poked"
              ? "animate-whale-tail"
              : state === "dragging"
                ? "animate-whale-dangle"
                : ""
          }
          style={{ transformOrigin: "78px 92px" }}
        >
          <path
            d="M74 92 C86 92 94 86 99 78 C105 74 113 77 108 85 C104 89 102 90 101 91 C107 93 114 98 107 104 C100 107 93 101 90 97 C85 98 79 98 74 96 Z"
            fill={`url(#${tailGradId})`}
            stroke="#091a38"
            strokeWidth="2.4"
            strokeLinejoin="round"
          />
          <path
            d="M79 95 C86 95 92 93 96 89"
            stroke="#bae6fd"
            strokeWidth="2"
            strokeLinecap="round"
            opacity="0.75"
          />
        </g>

        {/* Layer 3: Flowing Back Hair Silhouette */}
        <g data-layer="back-hair">
          <path
            d="M25 68 C21 44 33 17 60 17 C87 17 99 44 95 68 C97 82 91 96 82 99 C76 92 73 84 60 84 C47 84 44 92 38 99 C29 96 23 82 25 68 Z"
            fill={`url(#${hairTipGradId})`}
            stroke="#091a38"
            strokeWidth="2.6"
            strokeLinejoin="round"
          />
        </g>

        {/* Layer 4: Breathing Chibi Torso & Sailor Collar Outfit */}
        <g
          data-layer="body"
          className="animate-whale-breathe"
          style={{ transformOrigin: "60px 98px" }}
        >
          {/* Main tunic dress */}
          <path
            d="M42 82 C42 78 78 78 78 82 L83 106 C83 110 74 112 60 112 C46 112 37 110 37 106 Z"
            fill="#f8fafc"
            stroke="#091a38"
            strokeWidth="2.4"
            strokeLinejoin="round"
          />
          {/* Deep navy sailor collar */}
          <path
            d="M41 81 L60 95 L79 81 L76 90 L60 99 L44 90 Z"
            fill="#102a5c"
            stroke="#091a38"
            strokeWidth="2"
            strokeLinejoin="round"
          />
          {/* White sailor collar trim */}
          <path
            d="M45 84 L60 95 L75 84"
            stroke="#e0f2fe"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          {/* Ocean-teal ribbon bow */}
          <path
            d="M60 94 L53 91 L54 98 Z M60 94 L67 91 L66 98 Z"
            fill="#22d3ee"
            stroke="#091a38"
            strokeWidth="1.6"
            strokeLinejoin="round"
          />
          <circle cx="60" cy="94.5" r="2.6" fill="#38bdf8" stroke="#091a38" strokeWidth="1.5" />
          {/* Cute dangling chibi legs when dragging or jumping */}
          {(state === "dragging" || state === "celebrating") && (
            <g>
              <rect x="49" y="109" width="7" height="7" rx="3.5" fill="#102a5c" stroke="#091a38" strokeWidth="1.8" />
              <rect x="64" y="109" width="7" height="7" rx="3.5" fill="#102a5c" stroke="#091a38" strokeWidth="1.8" />
            </g>
          )}
        </g>

        {/* Layer 5: Head, Face, Bangs, Hairpins & Expressive Anime Eyes */}
        <g data-layer="head">
          {/* Chibi Face */}
          <ellipse
            cx="60"
            cy="58"
            rx="27"
            ry="24.5"
            fill={`url(#${skinGradId})`}
            stroke="#091a38"
            strokeWidth="2.4"
          />

          {/* Soft anime cheek blushes */}
          <ellipse
            cx="40.5"
            cy="65.5"
            rx={state === "poked" || state === "celebrating" ? 5.6 : 4.2}
            ry={state === "poked" || state === "celebrating" ? 3.1 : 2.2}
            fill="#fb7185"
            opacity={state === "poked" ? 0.72 : state === "celebrating" ? 0.58 : 0.38}
          />
          <ellipse
            cx="79.5"
            cy="65.5"
            rx={state === "poked" || state === "celebrating" ? 5.6 : 4.2}
            ry={state === "poked" || state === "celebrating" ? 3.1 : 2.2}
            fill="#fb7185"
            opacity={state === "poked" ? 0.72 : state === "celebrating" ? 0.58 : 0.38}
          />

          {/* Expressive Eyes per State */}
          <g data-layer="eyes">{renderEyes(state, eyeGradId)}</g>

          {/* Expressive Mouth per State */}
          <g data-layer="mouth">{renderMouth(state)}</g>

          {/* Layered Front Bangs & Side Hair Locks */}
          <path
            d="M31 53 C32 28 45 19 60 19 C75 19 88 28 89 53 C84 44 80 42 75 50 C71 39 63 37 59 48 C55 37 46 39 42 50 C38 43 35 45 31 53 Z"
            fill={`url(#${hairGradId})`}
            stroke="#091a38"
            strokeWidth="2.4"
            strokeLinejoin="round"
          />
          {/* Left & Right framing hair strands */}
          <path
            d="M31 50 C27 62 29 75 34 83 C36 74 36 64 36 55 Z"
            fill={`url(#${hairGradId})`}
            stroke="#091a38"
            strokeWidth="2"
            strokeLinejoin="round"
          />
          <path
            d="M89 50 C93 62 91 75 86 83 C84 74 84 64 84 55 Z"
            fill={`url(#${hairGradId})`}
            stroke="#091a38"
            strokeWidth="2"
            strokeLinejoin="round"
          />
          {/* Glossy anime hair highlight */}
          <path
            d="M44 31 C51 27 68 27 75 31"
            stroke="#bae6fd"
            strokeWidth="2.6"
            strokeLinecap="round"
            opacity="0.72"
          />

          {/* Signature Cute Whale-Tail Hairpin (top-left) */}
          <path
            d="M34 31 C26 23 23 14 33 17 C38 19 40 24 42 27 C45 21 52 18 51 25 C50 30 43 33 38 33 Z"
            fill="#38bdf8"
            stroke="#091a38"
            strokeWidth="2.1"
            strokeLinejoin="round"
          />
          <circle cx="38" cy="27" r="1.8" fill="#e0f2fe" />

          {/* Tiny ocean-pearl pin (top-right) */}
          <circle cx="80" cy="30" r="3.4" fill="#7dd3fc" stroke="#091a38" strokeWidth="1.8" />
          <circle cx="79" cy="29" r="1.1" fill="#ffffff" />

          {/* Headwear overlays: Exploring Round Glasses / Verifying Safety Goggles */}
          {state === "exploring" && (
            <g data-prop="glasses">
              <circle cx="48" cy="58" r="8.2" fill="#e0f2fe" fillOpacity="0.22" stroke="#fcd34d" strokeWidth="2.1" />
              <circle cx="72" cy="58" r="8.2" fill="#e0f2fe" fillOpacity="0.22" stroke="#fcd34d" strokeWidth="2.1" />
              <path d="M56.2 58 L63.8 58" stroke="#fcd34d" strokeWidth="2" strokeLinecap="round" />
            </g>
          )}
          {state === "verifying" && (
            <g data-prop="goggles">
              <rect
                x="37"
                y="50.5"
                width="20.5"
                height="14.5"
                rx="5.5"
                fill="#34d399"
                fillOpacity="0.22"
                stroke="#10b981"
                strokeWidth="2.2"
              />
              <rect
                x="62.5"
                y="50.5"
                width="20.5"
                height="14.5"
                rx="5.5"
                fill="#34d399"
                fillOpacity="0.22"
                stroke="#10b981"
                strokeWidth="2.2"
              />
              <path d="M57.5 57.5 L62.5 57.5" stroke="#10b981" strokeWidth="2.4" />
              <path d="M41 54 L46 54" stroke="#ecfdf5" strokeWidth="1.6" strokeLinecap="round" opacity="0.8" />
              <path d="M66.5 54 L71.5 54" stroke="#ecfdf5" strokeWidth="1.6" strokeLinecap="round" opacity="0.8" />
            </g>
          )}
        </g>

        {/* Layer 6: Hands & State-Specific Props */}
        <g data-layer="props">{renderHandsAndProps(state, beamGradId)}</g>
      </g>

      {/* Layer 7: Foreground Particles / Bubbles / Stars / Sweat / Confetti */}
      <g data-layer="particles">{renderParticles(state)}</g>
    </svg>
  );
}

function renderEyes(state: MascotState, eyeGradId: string) {
  switch (state) {
    case "idle_sleep":
      return (
        <g>
          <path d="M42 59 Q48 64 54 59" stroke="#091a38" strokeWidth="2.6" strokeLinecap="round" fill="none" />
          <path d="M66 59 Q72 64 78 59" stroke="#091a38" strokeWidth="2.6" strokeLinecap="round" fill="none" />
        </g>
      );

    case "celebrating":
      return (
        <g>
          <path d="M41.5 60 Q48 52 54.5 60" stroke="#091a38" strokeWidth="2.8" strokeLinecap="round" fill="none" />
          <path d="M65.5 60 Q72 52 78.5 60" stroke="#091a38" strokeWidth="2.8" strokeLinecap="round" fill="none" />
        </g>
      );

    case "poked":
      return (
        <g>
          <path d="M42 54 L53 58.5 L42 63" stroke="#091a38" strokeWidth="2.7" strokeLinecap="round" strokeLinejoin="round" fill="none" />
          <path d="M78 54 L67 58.5 L78 63" stroke="#091a38" strokeWidth="2.7" strokeLinecap="round" strokeLinejoin="round" fill="none" />
        </g>
      );

    case "retrying_stalled":
      return (
        <g>
          {/* Dizzy concentric swirl eyes */}
          <circle cx="48" cy="58.5" r="6.4" fill="#ffffff" stroke="#091a38" strokeWidth="2" />
          <path d="M48 58.5 m-3.5 0 a3.5 3.5 0 1 0 7 0 a2.2 2.2 0 1 0 -4.4 0" stroke="#0284c7" strokeWidth="1.8" strokeLinecap="round" fill="none" />
          <circle cx="72" cy="58.5" r="6.4" fill="#ffffff" stroke="#091a38" strokeWidth="2" />
          <path d="M72 58.5 m-3.5 0 a3.5 3.5 0 1 0 7 0 a2.2 2.2 0 1 0 -4.4 0" stroke="#0284c7" strokeWidth="1.8" strokeLinecap="round" fill="none" />
        </g>
      );

    case "dragging":
      return (
        <g>
          <circle cx="48" cy="58" r="6" fill={`url(#${eyeGradId})`} stroke="#091a38" strokeWidth="2" />
          <circle cx="46.2" cy="55.5" r="2.2" fill="#ffffff" />
          <circle cx="72" cy="58" r="6" fill={`url(#${eyeGradId})`} stroke="#091a38" strokeWidth="2" />
          <circle cx="70.2" cy="55.5" r="2.2" fill="#ffffff" />
        </g>
      );

    case "planning":
      return (
        <g className="animate-whale-blink" style={{ transformOrigin: "60px 58px" }}>
          <ellipse cx="48.5" cy="57.5" rx="5.8" ry="6.8" fill={`url(#${eyeGradId})`} stroke="#091a38" strokeWidth="1.9" />
          <circle cx="50.5" cy="54.8" r="2.2" fill="#ffffff" />
          <circle cx="46.8" cy="60.5" r="1.2" fill="#bae6fd" />
          <ellipse cx="72.5" cy="57.5" rx="5.8" ry="6.8" fill={`url(#${eyeGradId})`} stroke="#091a38" strokeWidth="1.9" />
          <circle cx="74.5" cy="54.8" r="2.2" fill="#ffffff" />
          <circle cx="70.8" cy="60.5" r="1.2" fill="#bae6fd" />
        </g>
      );

    case "waiting_approval":
      return (
        <g className="animate-whale-blink" style={{ transformOrigin: "60px 58px" }}>
          {/* Extra-large sparkling pleading anime eyes */}
          <ellipse cx="48" cy="58" rx="6.6" ry="7.8" fill={`url(#${eyeGradId})`} stroke="#091a38" strokeWidth="1.9" />
          <circle cx="45.6" cy="54.6" r="2.7" fill="#ffffff" />
          <circle cx="50.8" cy="61.2" r="1.5" fill="#fef3c7" />
          <ellipse cx="72" cy="58" rx="6.6" ry="7.8" fill={`url(#${eyeGradId})`} stroke="#091a38" strokeWidth="1.9" />
          <circle cx="69.6" cy="54.6" r="2.7" fill="#ffffff" />
          <circle cx="74.8" cy="61.2" r="1.5" fill="#fef3c7" />
        </g>
      );

    default:
      return (
        <g className="animate-whale-blink" style={{ transformOrigin: "60px 58px" }}>
          <ellipse cx="48" cy="58.5" rx="5.8" ry="7.1" fill={`url(#${eyeGradId})`} stroke="#091a38" strokeWidth="1.9" />
          <circle cx="46" cy="55.6" r="2.3" fill="#ffffff" />
          <circle cx="50.4" cy="61.4" r="1.2" fill="#bae6fd" />
          <ellipse cx="72" cy="58.5" rx="5.8" ry="7.1" fill={`url(#${eyeGradId})`} stroke="#091a38" strokeWidth="1.9" />
          <circle cx="70" cy="55.6" r="2.3" fill="#ffffff" />
          <circle cx="74.4" cy="61.4" r="1.2" fill="#bae6fd" />
        </g>
      );
  }
}

function renderMouth(state: MascotState) {
  switch (state) {
    case "idle_sleep":
      return <circle cx="60" cy="70.5" r="2.1" fill="#f472b6" opacity="0.65" />;
    case "celebrating":
      return (
        <path
          d="M54 68.5 Q60 76 66 68.5 Z"
          fill="#fb7185"
          stroke="#091a38"
          strokeWidth="1.8"
          strokeLinejoin="round"
        />
      );
    case "retrying_stalled":
      return (
        <path
          d="M54 71 Q57 68 60 71 Q63 68 66 71"
          stroke="#091a38"
          strokeWidth="2"
          strokeLinecap="round"
          fill="none"
        />
      );
    case "poked":
      return (
        <path
          d="M56.5 70.5 Q60 67.5 63.5 70.5"
          stroke="#091a38"
          strokeWidth="2.1"
          strokeLinecap="round"
          fill="none"
        />
      );
    case "dragging":
    case "waiting_approval":
      return (
        <ellipse
          cx="60"
          cy="70.5"
          rx="2.6"
          ry="3.1"
          fill="#fb7185"
          stroke="#091a38"
          strokeWidth="1.7"
        />
      );
    case "planning":
      return (
        <path
          d="M57 70.5 Q60 71.5 63 69.5"
          stroke="#091a38"
          strokeWidth="2"
          strokeLinecap="round"
          fill="none"
        />
      );
    default:
      return (
        <path
          d="M55.5 68.8 Q60 73.2 64.5 68.8"
          stroke="#091a38"
          strokeWidth="2"
          strokeLinecap="round"
          fill="none"
        />
      );
  }
}

function renderHandsAndProps(state: MascotState, beamGradId: string) {
  switch (state) {
    case "exploring":
      return (
        <g>
          {/* Code scroll in left hand */}
          <rect x="26" y="83" width="18" height="14" rx="3" fill="#e0f2fe" stroke="#091a38" strokeWidth="2" />
          <line x1="30" y1="88" x2="40" y2="88" stroke="#0284c7" strokeWidth="1.8" strokeLinecap="round" />
          <line x1="30" y1="92.5" x2="37" y2="92.5" stroke="#38bdf8" strokeWidth="1.8" strokeLinecap="round" />
          <circle cx="38" cy="94" r="5" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
          {/* Mini cyan searchlight in right hand */}
          <g className="animate-whale-searchlight" style={{ transformOrigin: "84px 86px" }}>
            <path d="M90 83 L116 62 L117 92 Z" fill={`url(#${beamGradId})`} />
            <rect x="78" y="81" width="13" height="8" rx="3" fill="#38bdf8" stroke="#091a38" strokeWidth="2" />
          </g>
          <circle cx="80" cy="89" r="5" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
        </g>
      );

    case "planning":
      return (
        <g>
          {/* Left hand resting thoughtfully under chin */}
          <circle cx="51" cy="79" r="5.2" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
          <circle cx="79" cy="94" r="5" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
          {/* Glowing idea lightbulb above top-right */}
          <g className="animate-whale-bob" style={{ transformOrigin: "96px 26px" }}>
            <circle cx="96" cy="24" r="8.5" fill="#fde68a" stroke="#091a38" strokeWidth="2" />
            <path d="M93 32 L99 32 L98 36 L94 36 Z" fill="#94a3b8" stroke="#091a38" strokeWidth="1.6" />
            <path d="M96 10 L96 13 M108 24 L105 24 M84 24 L87 24 M104 15 L102 17 M88 15 L90 17" stroke="#fcd34d" strokeWidth="2" strokeLinecap="round" />
          </g>
        </g>
      );

    case "coding":
      return (
        <g>
          {/* Mini glowing mechanical keyboard */}
          <rect x="33" y="96" width="54" height="14" rx="4.5" fill="#0f2347" stroke="#091a38" strokeWidth="2.2" />
          <rect x="37" y="99.5" width="7" height="3.2" rx="1" fill="#38bdf8" />
          <rect x="46" y="99.5" width="7" height="3.2" rx="1" fill="#7dd3fc" />
          <rect x="55" y="99.5" width="10" height="3.2" rx="1" fill="#22d3ee" />
          <rect x="67" y="99.5" width="7" height="3.2" rx="1" fill="#7dd3fc" />
          <rect x="76" y="99.5" width="7" height="3.2" rx="1" fill="#38bdf8" />
          <rect x="45" y="104.5" width="30" height="3" rx="1.2" fill="#bae6fd" opacity="0.85" />
          {/* Rapidly typing chibi hands */}
          <circle cx="44" cy="94" r="5.2" fill="#fff2eb" stroke="#091a38" strokeWidth="2" className="animate-whale-typing" />
          <circle
            cx="76"
            cy="94"
            r="5.2"
            fill="#fff2eb"
            stroke="#091a38"
            strokeWidth="2"
            className="animate-whale-typing"
            style={{ animationDelay: "0.12s" }}
          />
        </g>
      );

    case "verifying":
      return (
        <g>
          {/* Bubbling mint-green lab test flask */}
          <g className="animate-whale-bob" style={{ transformOrigin: "88px 88px" }}>
            <path
              d="M84 74 L92 74 L92 81 L99 95 C100 98 98 101 94 101 L82 101 C78 101 76 98 77 95 L84 81 Z"
              fill="#ecfdf5"
              stroke="#091a38"
              strokeWidth="2"
              strokeLinejoin="round"
            />
            <path
              d="M80 91 L96 91 L98.5 96 C99 98 97.5 100 94 100 L82 100 C78.5 100 77 98 77.5 96 Z"
              fill="#34d399"
            />
            <circle cx="86" cy="95" r="1.6" fill="#d1fae5" />
            <circle cx="91" cy="93.5" r="1.2" fill="#d1fae5" />
          </g>
          <circle cx="40" cy="92" r="5" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
          <circle cx="78" cy="91" r="5" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
        </g>
      );

    case "waiting_approval":
      return (
        <g>
          {/* Left hand knocking screen with amber ripple */}
          <circle cx="29" cy="83" r="8.5" stroke="#f59e0b" strokeWidth="1.8" opacity="0.65" className="animate-approval-ring" style={{ transformOrigin: "29px 83px" }} />
          <circle cx="32" cy="85" r="5.4" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
          {/* Right hand holding amber `!` attention paddle */}
          <line x1="91" y1="68" x2="91" y2="94" stroke="#091a38" strokeWidth="3" strokeLinecap="round" />
          <rect x="78" y="42" width="26" height="27" rx="8" fill="#f59e0b" stroke="#091a38" strokeWidth="2.3" />
          <rect x="89" y="48" width="4" height="10" rx="2" fill="#091a38" />
          <circle cx="91" cy="63" r="2.3" fill="#091a38" />
          <circle cx="87" cy="91" r="5.2" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
        </g>
      );

    case "retrying_stalled":
      return (
        <g>
          {/* Flustered waving chibi hands */}
          <circle cx="32" cy="84" r="5.2" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
          <circle cx="88" cy="84" r="5.2" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
          {/* Big anime sweat drop */}
          <path
            d="M89 35 C93 41 95 45 92.5 48 C90 50.5 85.5 49 85 45.5 C84.5 42.5 87 39 89 35 Z"
            fill="#7dd3fc"
            stroke="#091a38"
            strokeWidth="1.8"
            className="animate-whale-sweat"
          />
        </g>
      );

    case "celebrating":
      return (
        <g>
          {/* Both arms cheering skyward */}
          <circle cx="31" cy="77" r="5.4" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
          <circle cx="89" cy="77" r="5.4" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
        </g>
      );

    case "dragging":
      return (
        <g>
          {/* Dangling outstretched little arms */}
          <circle cx="33" cy="92" r="5" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
          <circle cx="87" cy="92" r="5" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
        </g>
      );

    default:
      return (
        <g>
          <circle cx="40" cy="95" r="5" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
          <circle cx="80" cy="95" r="5" fill="#fff2eb" stroke="#091a38" strokeWidth="2" />
        </g>
      );
  }
}

function renderParticles(state: MascotState) {
  switch (state) {
    case "idle_sleep":
      return (
        <g>
          <circle cx="86" cy="30" r="3.2" fill="#bae6fd" opacity="0.7" className="animate-whale-bubble" />
          <circle
            cx="95"
            cy="20"
            r="4.5"
            fill="#c7d2fe"
            opacity="0.55"
            className="animate-whale-bubble"
            style={{ animationDelay: "0.9s" }}
          />
          <text x="96" y="34" fill="#a5b4fc" fontSize="11" fontWeight="700" className="animate-whale-bubble">
            zZ
          </text>
        </g>
      );

    case "coding":
      return (
        <g>
          <circle cx="24" cy="40" r="2.8" fill="#38bdf8" className="animate-whale-bubble" />
          <circle cx="98" cy="44" r="2.4" fill="#7dd3fc" className="animate-whale-bubble" style={{ animationDelay: "0.7s" }} />
          <text x="16" y="64" fill="#7dd3fc" fontSize="10" fontWeight="700" className="animate-whale-bubble" style={{ animationDelay: "0.35s" }}>
            {"</>"}
          </text>
        </g>
      );

    case "celebrating":
      return (
        <g>
          <path
            d="M22 30 L24.5 23 L27 30 L34 32.5 L27 35 L24.5 42 L22 35 L15 32.5 Z"
            fill="#fde047"
            className="animate-whale-confetti"
          />
          <path
            d="M95 24 L97 18 L99 24 L105 26 L99 28 L97 34 L95 28 L89 26 Z"
            fill="#7dd3fc"
            className="animate-whale-confetti"
            style={{ animationDelay: "0.4s" }}
          />
          <circle cx="34" cy="18" r="3" fill="#38bdf8" className="animate-whale-confetti" style={{ animationDelay: "0.2s" }} />
          <circle cx="88" cy="16" r="2.8" fill="#f472b6" className="animate-whale-confetti" style={{ animationDelay: "0.7s" }} />
        </g>
      );

    case "poked":
      return (
        <g>
          {/* Floating cute pink heart */}
          <path
            d="M92 26 C92 22 97 20 99 24 C101 20 106 22 106 26 C106 31 99 35 99 35 C99 35 92 31 92 26 Z"
            fill="#f472b6"
            stroke="#091a38"
            strokeWidth="1.5"
            className="animate-whale-bubble"
          />
          <circle cx="24" cy="34" r="3" fill="#7dd3fc" className="animate-whale-bubble" />
        </g>
      );

    case "retrying_stalled":
      return (
        <g>
          <circle cx="22" cy="70" r="2.8" fill="#fb7185" className="animate-whale-bubble" />
          <circle cx="100" cy="68" r="2.6" fill="#fdba74" className="animate-whale-bubble" style={{ animationDelay: "0.5s" }} />
        </g>
      );

    default:
      return (
        <g>
          <circle cx="94" cy="34" r="2.6" fill="#7dd3fc" opacity="0.65" className="animate-whale-bubble" />
        </g>
      );
  }
}

export default DefaultWhaleSvg;
