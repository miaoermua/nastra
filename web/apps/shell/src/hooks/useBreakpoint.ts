import { useSyncExternalStore } from "react";

/** Responsive tiers from docs/design.md "响应式降级". */
export type Breakpoint = "mobile" | "compact" | "full";

export const MOBILE_MAX = 768;
export const COMPACT_MAX = 1024;

export function resolveBreakpoint(width: number): Breakpoint {
  if (width < MOBILE_MAX) return "mobile";
  if (width < COMPACT_MAX) return "compact";
  return "full";
}

function subscribe(onChange: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  window.addEventListener("resize", onChange);
  return () => window.removeEventListener("resize", onChange);
}

function snapshot(): Breakpoint {
  if (typeof window === "undefined") return "full";
  return resolveBreakpoint(window.innerWidth);
}

/**
 * Current breakpoint: ≥1024 full layout, 768–1023 compact taskbar,
 * <768 mobile single-window + bottom tabs.
 */
export function useBreakpoint(): Breakpoint {
  return useSyncExternalStore(subscribe, snapshot, () => "full");
}
