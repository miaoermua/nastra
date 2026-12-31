import { useMemo } from "react";

/**
 * Preset tile palette for icon-less apps (docs/design.md "图标策略").
 * The same app id always resolves to the same colour.
 */
export const ICON_PALETTE = [
  "#e57373",
  "#f06292",
  "#ba68c8",
  "#9575cd",
  "#7986cb",
  "#64b5f6",
  "#4fc3f7",
  "#4dd0e1",
  "#4db6ac",
  "#81c784",
  "#aed581",
  "#dce775",
  "#fff176",
  "#ffd54f",
  "#ffb74d",
  "#ff8a65",
] as const;

/** Stable colour for an app id: FNV-style rolling hash modulo the palette. */
export function iconColorFor(id: string): string {
  let hash = 0;
  for (let i = 0; i < id.length; i += 1) {
    hash = (hash * 31 + id.charCodeAt(i)) >>> 0;
  }
  const palette = ICON_PALETTE[hash % ICON_PALETTE.length];
  return palette ?? ICON_PALETTE[0];
}

export function useIconColor(id: string): string {
  return useMemo(() => iconColorFor(id), [id]);
}
