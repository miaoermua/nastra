import { useEffect, useRef } from "react";
import type { DecorEffectId, ThemeName } from "@nastra/settings/store";
import { DecorEngine, getDecorEffect } from "../wallpaper/decor";

export interface DecorCanvasProps {
  effect: DecorEffectId;
  intensity: number;
  speed: number;
  /** Particle colour, or "auto" for the effect's theme-aware default. */
  color: string;
  theme: ThemeName;
}

/**
 * Full-size canvas driven by DecorEngine. The engine is created once and
 * reconfigured in place so slider changes take effect immediately without
 * rebuilding the particle pool (docs/design.md "动态装饰").
 */
export function DecorCanvas({ effect, intensity, speed, color, theme }: DecorCanvasProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const engineRef = useRef<DecorEngine | null>(null);
  const themeRef = useRef<ThemeName>(theme);
  themeRef.current = theme;

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const engine = new DecorEngine(canvas, {
      effect: getDecorEffect(effect),
      getTheme: () => themeRef.current,
      intensity,
      speed,
      color: color === "auto" ? null : color,
    });
    engineRef.current = engine;

    const resize = () => engine.resize(canvas.clientWidth, canvas.clientHeight);
    resize();
    const observer =
      typeof ResizeObserver === "undefined" ? null : new ResizeObserver(resize);
    observer?.observe(canvas);

    const startIfAllowed = () => {
      if (!engine.prefersReducedMotion() && document.visibilityState !== "hidden") {
        engine.start();
      }
    };
    startIfAllowed();

    const unsubscribeMotion = engine.onReducedMotionChange((reduced) => {
      if (reduced) engine.stop();
      else startIfAllowed();
    });
    const onVisibility = () => {
      if (document.visibilityState === "hidden") engine.stop();
      else startIfAllowed();
    };
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      unsubscribeMotion();
      observer?.disconnect();
      engine.dispose();
      engineRef.current = null;
    };
    // Engine lives for the lifetime of the canvas; prop changes are applied
    // through the effects below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    engineRef.current?.setEffect(getDecorEffect(effect));
  }, [effect]);

  useEffect(() => {
    engineRef.current?.setOptions({
      intensity,
      speed,
      color: color === "auto" ? null : color,
    });
  }, [intensity, speed, color]);

  return <canvas ref={canvasRef} className="block h-full w-full" />;
}
