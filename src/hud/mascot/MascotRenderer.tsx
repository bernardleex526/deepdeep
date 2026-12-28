/**
 * MascotRenderer — Multi-Backend Character Renderer (DESIGN.md Section 8.3)
 *
 * Supports `svg-rig` / `svg_rig`, `spritesheet`, `webp`, `gif`, and `apng`
 * skins defined by `SkinManifest`, with automatic `fallback_state` resolution,
 * resilient fallback to `DefaultWhaleSvg` on missing/broken assets, and
 * automatic animation pause when hidden or idle for >30s.
 */

import { convertFileSrc } from "@tauri-apps/api/core";
import { useEffect, useMemo, useState, type CSSProperties } from "react";
import { isTauriRuntime } from "../../api/tauri";
import type {
  MascotState,
  SkinManifest,
  SkinStateAsset,
} from "../../types/ipc";
import { DefaultWhaleSvg } from "./DefaultWhaleSvg";

export interface MascotRendererProps {
  state: MascotState;
  manifest?: SkinManifest | null;
  size?: number;
  paused?: boolean;
  className?: string;
  onClick?: () => void;
  onDoubleClick?: () => void;
}

const IDLE_HIBERNATE_MS = 30_000;

export function resolveAssetSrc(rawSrc: string): string {
  if (
    rawSrc.startsWith("http://") ||
    rawSrc.startsWith("https://") ||
    rawSrc.startsWith("data:") ||
    rawSrc.startsWith("blob:") ||
    rawSrc.startsWith("asset:") ||
    rawSrc.startsWith("tauri://")
  ) {
    return rawSrc;
  }
  if (isTauriRuntime()) {
    try {
      return convertFileSrc(rawSrc);
    } catch {
      return rawSrc;
    }
  }
  return rawSrc;
}

function normalizeAssetType(
  rawType: SkinStateAsset["type"] | undefined,
): "svg-rig" | "spritesheet" | "webp" | "gif" | "apng" {
  if (!rawType || rawType === "svg_rig" || rawType === "svg-rig") {
    return "svg-rig";
  }
  return rawType;
}

export function MascotRenderer({
  state,
  manifest,
  size,
  paused = false,
  className = "",
  onClick,
  onDoubleClick,
}: MascotRendererProps) {
  const [imageErrorKey, setImageErrorKey] = useState<string | null>(null);
  const [docHidden, setDocHidden] = useState<boolean>(
    typeof document !== "undefined" ? document.hidden : false,
  );
  const [idleHibernated, setIdleHibernated] = useState<boolean>(false);

  // Pause animations whenever document/window becomes hidden (DESIGN.md Section 8.1)
  useEffect(() => {
    if (typeof document === "undefined") return;
    const onVisibility = () => setDocHidden(document.hidden);
    document.addEventListener("visibilitychange", onVisibility);
    return () => document.removeEventListener("visibilitychange", onVisibility);
  }, []);

  // Auto-pause after 30s of continuous idle_sleep to keep background CPU near 0%
  useEffect(() => {
    if (state !== "idle_sleep") {
      setIdleHibernated(false);
      return;
    }
    const timer = setTimeout(() => {
      setIdleHibernated(true);
    }, IDLE_HIBERNATE_MS);
    return () => clearTimeout(timer);
  }, [state]);

  const effectiveSize = size ?? manifest?.default_size?.width ?? 72;
  const effectivePaused = paused || docHidden || idleHibernated;

  const resolved = useMemo(() => {
    if (!manifest) {
      return { asset: null as SkinStateAsset | null, resolvedState: state };
    }
    const direct = manifest.states[state];
    if (direct) {
      return { asset: direct, resolvedState: state };
    }
    const fallbackKey = manifest.fallback_state as MascotState;
    const fallbackAsset = manifest.states[fallbackKey] ?? null;
    return {
      asset: fallbackAsset,
      resolvedState: fallbackAsset ? fallbackKey : state,
    };
  }, [manifest, state]);

  const asset = resolved.asset;
  const normalizedType = normalizeAssetType(asset?.type);
  const rawSrc = asset?.src?.trim() ?? "";
  const errorKey = `${manifest?.id ?? "default"}:${resolved.resolvedState}:${rawSrc}`;
  const hasFailed = imageErrorKey === errorKey;

  const useBuiltinWhale =
    !asset ||
    hasFailed ||
    (normalizedType === "svg-rig" &&
      (!rawSrc || rawSrc.startsWith("builtin:"))) ||
    (normalizedType !== "svg-rig" && !rawSrc);

  const rendererLabel = useBuiltinWhale ? "svg-rig" : normalizedType;

  const wrapperProps = {
    className: `relative inline-flex items-center justify-center select-none ${className}`,
    style: { width: effectiveSize, height: effectiveSize },
    "data-renderer-type": rendererLabel,
    "data-mascot-state": state,
    "data-hud-paused": effectivePaused ? "true" : "false",
    onClick,
    onDoubleClick,
  };

  if (useBuiltinWhale) {
    return (
      <div {...wrapperProps}>
        <DefaultWhaleSvg
          state={state}
          size={effectiveSize}
          paused={effectivePaused}
          title={manifest?.name ?? "深潜鲸鱼娘"}
        />
      </div>
    );
  }

  const assetUrl = resolveAssetSrc(rawSrc);

  if (normalizedType === "spritesheet" && asset) {
    const frames = Math.max(1, asset.frames ?? 1);
    const fps = Math.max(1, asset.fps ?? 10);
    const frameW = Math.max(1, asset.frame_width ?? effectiveSize);
    const frameH = Math.max(1, asset.frame_height ?? effectiveSize);
    const aspectScale = effectiveSize / Math.max(frameW, frameH);
    const drawW = Math.round(frameW * aspectScale);
    const drawH = Math.round(frameH * aspectScale);
    const totalSheetW = drawW * frames;
    const isLoop = asset.loop !== false;
    const stepCount = isLoop ? frames : Math.max(1, frames - 1);
    const endOffsetPx = isLoop ? totalSheetW : drawW * Math.max(0, frames - 1);
    const durationSec = stepCount / fps;

    const spriteStyle: CSSProperties & Record<string, string> = {
      width: `${drawW}px`,
      height: `${drawH}px`,
      backgroundImage: `url("${assetUrl}")`,
      backgroundRepeat: "no-repeat",
      backgroundSize: `${totalSheetW}px ${drawH}px`,
      backgroundPosition: "0px 0px",
      animationName: frames > 1 ? "deepdeep-sprite-step" : "none",
      animationDuration: `${durationSec.toFixed(3)}s`,
      animationTimingFunction: `steps(${stepCount})`,
      animationIterationCount: isLoop ? "infinite" : "1",
      animationFillMode: isLoop ? "none" : "forwards",
      animationPlayState: effectivePaused ? "paused" : "running",
      "--dd-sprite-end": `-${endOffsetPx}px`,
    };

    return (
      <div {...wrapperProps}>
        <div
          role="img"
          aria-label={`${manifest?.name ?? "Mascot"} (${state})`}
          data-spritesheet-frames={frames}
          style={spriteStyle}
        />
        {/* Hidden load probe triggers clean fallback to DefaultWhaleSvg if asset fails */}
        <img
          src={assetUrl}
          alt=""
          aria-hidden="true"
          className="hidden"
          onError={() => setImageErrorKey(errorKey)}
        />
      </div>
    );
  }

  // Animated raster (`webp`, `gif`, `apng`) or external sanitized `.svg`
  return (
    <div {...wrapperProps}>
      <img
        src={assetUrl}
        alt={`${manifest?.name ?? "Mascot"} (${state})`}
        width={effectiveSize}
        height={effectiveSize}
        draggable={false}
        className="h-full w-full object-contain pointer-events-none"
        onError={() => setImageErrorKey(errorKey)}
      />
    </div>
  );
}

export default MascotRenderer;
