import { memo } from "react";
import type { MascotState } from "../../types/ipc";

export interface DefaultWhaleSvgProps {
  state: MascotState;
  size?: number;
  paused?: boolean;
  className?: string;
  title?: string;
}

export const DefaultWhaleSvg = memo(function DefaultWhaleSvg({
  state,
  size = 72,
  paused = false,
  className = "",
  title = "深潜鲸鱼娘",
}: DefaultWhaleSvgProps) {
  return (
    <svg
      role="img"
      aria-label={title}
      data-mascot-state={state}
      data-hud-paused={paused}
      className={`whale ${className}`}
      width={size}
      height={size}
      viewBox="0 0 100 100"
      overflow="visible"
    >
      <image
        data-prop={
          state === "exploring"
            ? "glasses"
            : state === "verifying"
              ? "goggles"
              : undefined
        }
        href={`/whale/${state}.webp`}
        width="100"
        height="100"
      />
      {state === "coding" && (
        <g
          className="keys"
          stroke="#3971ff"
          strokeWidth="1.8"
          strokeLinecap="round"
        >
          <path d="M9 63l-4 -3 M12 59l-2 -5 M15 57v-3" />
        </g>
      )}
      {state === "verifying" && (
        <path
          className="glint"
          fill="white"
          d="M41 41l1 5 5 1-5 1-1 5-1-5-5-1 5-1z"
        />
      )}
      {state === "idle_sleep" && (
        <g className="dream" fill="#c7edff" stroke="#539dfb" strokeWidth=".5">
          <circle cx="76" cy="19" r="3" />
          <circle cx="83" cy="11" r="5" />
        </g>
      )}
    </svg>
  );
});

export default DefaultWhaleSvg;
