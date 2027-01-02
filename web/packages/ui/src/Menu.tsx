import {
  useEffect,
  useRef,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { cn } from "./cn";

/**
 * A menu entry shared by `ContextMenu` and `DropdownMenu`.
 *
 * `separator` and `label` (section heading) are structure only. `action` is a
 * focusable item: it can carry a leading icon, a right-aligned shortcut hint,
 * a `checked` state and a `danger` tone.
 */
export type MenuItem =
  | { type: "separator" }
  | { type: "label"; label: string }
  | {
      type: "action";
      label: string;
      onSelect?: () => void;
      disabled?: boolean;
      /** Destructive action: danger colour, danger-soft hover surface. */
      danger?: boolean;
      /** Optional leading glyph; ignored when `checked` is defined. */
      icon?: ReactNode;
      /** Shortcut hint shown on the right (e.g. "⌘K"). */
      shortcut?: string;
      /** Menuitemcheckbox state; renders a check indicator in the icon slot. */
      checked?: boolean;
    };

export interface MenuListCloseOptions {
  /** Return focus to the trigger when the menu closes. Default true. */
  restoreFocus?: boolean;
}

export interface MenuListProps {
  items: MenuItem[];
  onClose: (options?: MenuListCloseOptions) => void;
  /** Optional ref to the menu container, used by anchored menus to measure. */
  menuRef?: RefObject<HTMLDivElement | null>;
  id?: string;
  ariaLabel?: string;
  className?: string;
  style?: CSSProperties;
  /** Entry focused on open. `container` focuses the menu itself (no highlight). */
  initialFocus?: "first" | "last" | "container";
  /** CSS transform-origin for the pop-in animation; matches the flip side. */
  transformOrigin?: string;
}

/** Selector matches the WAI-ARIA menu button keyboard model. */
export function MenuList({
  items,
  onClose,
  menuRef,
  id,
  ariaLabel,
  className,
  style,
  initialFocus = "first",
  transformOrigin,
}: MenuListProps) {
  const listRef = useRef<HTMLDivElement | null>(null);
  const itemRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const typeahead = useRef({ text: "", timer: 0 });

  // Indices of actionable, enabled items — the only ones keyboard nav visits.
  const focusable = items.flatMap((item, index) =>
    item.type === "action" && !item.disabled ? [index] : [],
  );
  const hasIcons = items.some(
    (item) => item.type === "action" && (item.icon !== undefined || item.checked !== undefined),
  );

  function setMenuElement(el: HTMLDivElement | null): void {
    listRef.current = el;
    if (menuRef) menuRef.current = el;
  }

  function activeItemIndex(): number {
    const active = document.activeElement;
    return itemRefs.current.findIndex((el) => el !== null && el === active);
  }

  function focusIndex(index: number | undefined): void {
    if (index === undefined) {
      listRef.current?.focus();
      return;
    }
    itemRefs.current[index]?.focus();
  }

  // Initial focus, once when the menu mounts.
  useEffect(() => {
    if (initialFocus === "container") {
      listRef.current?.focus();
      return;
    }
    focusIndex(initialFocus === "last" ? focusable[focusable.length - 1] : focusable[0]);
    return () => window.clearTimeout(typeahead.current.timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  function move(direction: 1 | -1 | "first" | "last"): void {
    if (focusable.length === 0) return;
    if (direction === "first") return focusIndex(focusable[0]);
    if (direction === "last") return focusIndex(focusable[focusable.length - 1]);
    const position = focusable.indexOf(activeItemIndex());
    const next =
      position === -1
        ? direction === 1
          ? 0
          : focusable.length - 1
        : (position + direction + focusable.length) % focusable.length;
    focusIndex(focusable[next]);
  }

  function searchByText(char: string): void {
    const state = typeahead.current;
    state.text += char.toLowerCase();
    window.clearTimeout(state.timer);
    state.timer = window.setTimeout(() => {
      state.text = "";
    }, 500);
    const current = focusable.indexOf(activeItemIndex());
    const ordered = [
      ...focusable.slice(current + 1),
      ...focusable.slice(0, current + 1),
    ];
    const match = ordered.find((index) => {
      const item = items[index];
      return item?.type === "action" && item.label.toLowerCase().startsWith(state.text);
    });
    if (match !== undefined) focusIndex(match);
  }

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>): void {
    if (event.nativeEvent.isComposing) return;
    switch (event.key) {
      case "ArrowDown":
        event.preventDefault();
        move(1);
        break;
      case "ArrowUp":
        event.preventDefault();
        move(-1);
        break;
      case "Home":
        event.preventDefault();
        move("first");
        break;
      case "End":
        event.preventDefault();
        move("last");
        break;
      case "Escape":
        event.preventDefault();
        event.stopPropagation();
        onClose();
        break;
      case "Tab":
        // Close and hand focus back to the trigger; the next Tab continues
        // from there instead of landing inside the portalled menu.
        event.preventDefault();
        onClose();
        break;
      default:
        if (
          event.key.length === 1 &&
          !event.metaKey &&
          !event.ctrlKey &&
          !event.altKey
        ) {
          searchByText(event.key);
        }
    }
  }

  return (
    <div
      ref={setMenuElement}
      id={id}
      role="menu"
      aria-label={ariaLabel}
      tabIndex={-1}
      className={cn("nui-menu nui-anim-pop", className)}
      style={{ ...style, transformOrigin }}
      onKeyDown={onKeyDown}
      onContextMenu={(event) => event.preventDefault()}
    >
      {items.map((item, index) => {
        if (item.type === "separator") {
          return <div key={`separator-${index}`} role="separator" className="nui-menu-separator" />;
        }
        if (item.type === "label") {
          return (
            <div key={`label-${index}`} role="presentation" className="nui-menu-label">
              {item.label}
            </div>
          );
        }
        const checkable = item.checked !== undefined;
        return (
          <button
            key={`item-${index}-${item.label}`}
            ref={(el) => {
              itemRefs.current[index] = el;
            }}
            type="button"
            role={checkable ? "menuitemcheckbox" : "menuitem"}
            aria-checked={checkable ? item.checked : undefined}
            disabled={item.disabled}
            tabIndex={-1}
            data-danger={item.danger ? "true" : undefined}
            className="nui-menu-item"
            onClick={() => {
              if (item.disabled) return;
              item.onSelect?.();
              onClose();
            }}
            onPointerEnter={(event) => {
              if (!item.disabled) event.currentTarget.focus();
            }}
          >
            {hasIcons ? (
              <span className="nui-menu-item-icon" aria-hidden="true">
                {item.checked ? <CheckGlyph /> : item.icon}
              </span>
            ) : null}
            <span className="nui-menu-item-label">{item.label}</span>
            {item.shortcut ? <kbd className="nui-menu-item-shortcut">{item.shortcut}</kbd> : null}
          </button>
        );
      })}
    </div>
  );
}

function CheckGlyph() {
  return (
    <svg
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.8}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M3.5 8.5l3 3 6-7" />
    </svg>
  );
}
