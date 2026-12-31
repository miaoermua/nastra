import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { cn } from "./cn";

export type ContextMenuItem =
  | { type: "separator" }
  | { type: "action"; label: string; onSelect?: () => void; disabled?: boolean };

export interface ContextMenuProps {
  /** Viewport coordinates from the triggering `contextmenu` event. */
  x: number;
  y: number;
  items: ContextMenuItem[];
  onClose: () => void;
}

const MENU_WIDTH = 176;

/** Hand-written context menu: fixed positioning, click-outside and Esc close. */
export function ContextMenu({ x, y, items, onClose }: ContextMenuProps) {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape") onClose();
    }
    function onPointerDown(event: PointerEvent) {
      if (ref.current && !ref.current.contains(event.target as Node)) onClose();
    }
    window.addEventListener("keydown", onKey);
    window.addEventListener("pointerdown", onPointerDown);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("pointerdown", onPointerDown);
    };
  }, [onClose]);

  // Clamp to the viewport so menus near an edge stay reachable.
  const left = Math.min(x, window.innerWidth - MENU_WIDTH - 8);
  const top = Math.min(y, Math.max(8, window.innerHeight - items.length * 32 - 16));

  // Portalled to <body>: `fixed` coordinates are viewport-relative, and
  // ancestors with backdrop-filter (taskbar, top bar) would otherwise become
  // the containing block and shift the menu.
  return createPortal(
    <div
      ref={ref}
      role="menu"
      style={{ left, top, width: MENU_WIDTH }}
      className={cn(
        "fixed z-50 rounded-md border border-zinc-200 bg-white py-1 shadow-lg",
        "dark:border-zinc-700 dark:bg-zinc-900",
      )}
    >
      {items.map((item, index) =>
        item.type === "separator" ? (
          <div key={`sep-${index}`} className="my-1 border-t border-zinc-200 dark:border-zinc-700" />
        ) : (
          <button
            key={item.label}
            type="button"
            role="menuitem"
            disabled={item.disabled}
            onClick={() => {
              item.onSelect?.();
              onClose();
            }}
            className={cn(
              "block w-full px-3 py-1.5 text-left text-xs",
              "hover:bg-zinc-100 dark:hover:bg-zinc-800",
              "disabled:pointer-events-none disabled:opacity-50",
            )}
          >
            {item.label}
          </button>
        ),
      )}
    </div>,
    document.body,
  );
}