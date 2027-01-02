import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
  type Ref,
} from "react";
import { createPortal } from "react-dom";
import { MenuList, type MenuItem } from "./Menu";

export type DropdownAlign = "start" | "end";

export interface DropdownTriggerProps {
  ref: Ref<HTMLButtonElement>;
  onClick: () => void;
  onKeyDown: (event: KeyboardEvent<HTMLButtonElement>) => void;
  disabled?: boolean;
  "aria-haspopup": "menu";
  "aria-expanded": boolean;
  "aria-controls": string | undefined;
}

export interface DropdownMenuProps {
  items: MenuItem[];
  /**
   * Render the trigger; spread the provided props onto one `<button>`.
   * Keyboard (ArrowDown/ArrowUp/Enter/Space) and ARIA wiring come with it.
   */
  trigger: (props: DropdownTriggerProps) => ReactNode;
  /** Accessible name for the menu list. */
  ariaLabel?: string;
  /** Menu edge to align with the trigger edge. Default `start`. */
  align?: DropdownAlign;
  disabled?: boolean;
  menuClassName?: string;
}

const VIEWPORT_PADDING = 8;
const TRIGGER_GAP = 6;

/**
 * Trigger-anchored menu. Measures the trigger and the menu after mount and
 * flips above the trigger when there is no room below; keeps the menu inside
 * the viewport on scroll and resize. The menu list itself (keyboard nav,
 * typeahead, sections, icons, shortcuts) is shared with `ContextMenu`.
 */
export function DropdownMenu({
  items,
  trigger,
  ariaLabel,
  align = "start",
  disabled = false,
  menuClassName,
}: DropdownMenuProps) {
  const [open, setOpen] = useState(false);
  const [initialFocus, setInitialFocus] = useState<"first" | "last">("first");
  const [position, setPosition] = useState<{
    left: number;
    top: number;
    placement: "bottom" | "top";
  } | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const menuId = useId();

  const close = useCallback((options?: { restoreFocus?: boolean }) => {
    setOpen(false);
    setPosition(null);
    if (options?.restoreFocus !== false) triggerRef.current?.focus();
  }, []);

  const openMenu = useCallback(
    (focus: "first" | "last") => {
      if (disabled) return;
      setInitialFocus(focus);
      setOpen(true);
    },
    [disabled],
  );

  const updatePosition = useCallback(() => {
    const triggerEl = triggerRef.current;
    const menuEl = menuRef.current;
    if (!triggerEl || !menuEl) return;
    const rect = triggerEl.getBoundingClientRect();
    const menu = menuEl.getBoundingClientRect();

    const below = rect.bottom + TRIGGER_GAP;
    const above = rect.top - TRIGGER_GAP - menu.height;
    const fitsBelow = below + menu.height <= window.innerHeight - VIEWPORT_PADDING;
    const placement: "bottom" | "top" = !fitsBelow && above >= VIEWPORT_PADDING ? "top" : "bottom";
    const top = Math.max(
      VIEWPORT_PADDING,
      Math.min(
        placement === "top" ? above : below,
        window.innerHeight - menu.height - VIEWPORT_PADDING,
      ),
    );
    const rawLeft = align === "end" ? rect.right - menu.width : rect.left;
    const left = Math.max(
      VIEWPORT_PADDING,
      Math.min(rawLeft, window.innerWidth - menu.width - VIEWPORT_PADDING),
    );
    setPosition({ left, top, placement });
  }, [align]);

  // Position before paint, then follow scroll/resize and menu resizes.
  useLayoutEffect(() => {
    if (!open) return;
    updatePosition();
    const menuEl = menuRef.current;
    const observer = new ResizeObserver(() => updatePosition());
    if (menuEl) observer.observe(menuEl);
    window.addEventListener("resize", updatePosition);
    window.addEventListener("scroll", updatePosition, true);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", updatePosition);
      window.removeEventListener("scroll", updatePosition, true);
    };
  }, [open, updatePosition]);

  // Pointer down outside the menu and its trigger closes it.
  useEffect(() => {
    if (!open) return;
    function onPointerDown(event: PointerEvent): void {
      const target = event.target as Node | null;
      if (!target) return;
      if (menuRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      close({ restoreFocus: false });
    }
    window.addEventListener("pointerdown", onPointerDown, true);
    return () => window.removeEventListener("pointerdown", onPointerDown, true);
  }, [open, close]);

  const triggerProps: DropdownTriggerProps = {
    ref: (el) => {
      triggerRef.current = el;
    },
    onClick: () => {
      if (open) close();
      else openMenu("first");
    },
    onKeyDown: (event) => {
      if (event.key === "ArrowDown" || event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        if (open) close();
        else openMenu("first");
      } else if (event.key === "ArrowUp") {
        event.preventDefault();
        if (open) close();
        else openMenu("last");
      } else if (event.key === "Escape" && open) {
        event.preventDefault();
        close();
      }
    },
    disabled: disabled || undefined,
    "aria-haspopup": "menu",
    "aria-expanded": open,
    "aria-controls": open ? menuId : undefined,
  };

  const origin =
    position?.placement === "top"
      ? align === "end"
        ? "bottom right"
        : "bottom left"
      : align === "end"
        ? "top right"
        : "top left";

  // No visibility hiding here: the layout effect above positions the menu
  // before the first paint, and a hidden (visibility) menu cannot take focus
  // when MenuList's mount effect runs.
  const style: CSSProperties = position
    ? { left: position.left, top: position.top }
    : { left: 0, top: 0 };

  return (
    <>
      {trigger(triggerProps)}
      {open
        ? createPortal(
            <MenuList
              id={menuId}
              menuRef={menuRef}
              items={items}
              ariaLabel={ariaLabel}
              initialFocus={initialFocus}
              onClose={close}
              className={menuClassName}
              style={style}
              transformOrigin={origin}
            />,
            document.body,
          )
        : null}
    </>
  );
}
