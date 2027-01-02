import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { MenuList, type MenuItem } from "./Menu";

/** Backwards-compatible alias; both menus share the same item model. */
export type ContextMenuItem = MenuItem;

export interface ContextMenuProps {
  /** Viewport coordinates from the triggering `contextmenu` event. */
  x: number;
  y: number;
  items: ContextMenuItem[];
  onClose: () => void;
  ariaLabel?: string;
}

const VIEWPORT_PADDING = 8;

/**
 * Pointer-anchored menu. Positioning and clamping use the menu's measured
 * size (not an item-count estimate), so separators, labels and shortcuts do
 * not push the menu off a viewport edge. Keyboard handling lives in
 * `MenuList`, shared with `DropdownMenu`.
 */
export function ContextMenu({ x, y, items, onClose, ariaLabel }: ContextMenuProps) {
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [position, setPosition] = useState<{ left: number; top: number } | null>(null);

  // Measure before paint and clamp inside the viewport.
  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const left = Math.max(
      VIEWPORT_PADDING,
      Math.min(x, window.innerWidth - rect.width - VIEWPORT_PADDING),
    );
    const top = Math.max(
      VIEWPORT_PADDING,
      Math.min(y, window.innerHeight - rect.height - VIEWPORT_PADDING),
    );
    setPosition({ left, top });
  }, [x, y, items]);

  // Click outside closes; Esc is handled inside MenuList (and re-checked here
  // for the case where focus never reached the menu); resize closes.
  useEffect(() => {
    function onPointerDown(event: PointerEvent): void {
      if (menuRef.current && !menuRef.current.contains(event.target as Node)) onClose();
    }
    function onKeyDown(event: KeyboardEvent): void {
      if (event.key === "Escape") onClose();
    }
    function onResize(): void {
      onClose();
    }
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("resize", onResize);
    };
  }, [onClose]);

  // Portalled to <body>: fixed coordinates are viewport-relative, and
  // ancestors with backdrop-filter (taskbar, top bar) would otherwise become
  // the containing block and shift the menu.
  return createPortal(
    <MenuList
      menuRef={menuRef}
      items={items}
      onClose={onClose}
      ariaLabel={ariaLabel}
      initialFocus="container"
      transformOrigin="top left"
      style={{ left: position?.left ?? x, top: position?.top ?? y }}
    />,
    document.body,
  );
}
