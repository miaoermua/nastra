import { useRef, type KeyboardEvent, type ReactNode } from "react";
import { cn } from "./cn";

export interface TabItem {
  /** Stable id; also the controlled `value` the parent tracks. */
  id: string;
  /** Visible label. */
  label: string;
  /** Optional leading icon (e.g. a lucide element). */
  icon?: ReactNode;
}

export interface TabsProps {
  items: TabItem[];
  /** The active tab id (controlled). */
  value: string;
  onChange: (id: string) => void;
  /** Accessible name for the tab group. */
  ariaLabel?: string;
  className?: string;
}

/**
 * Horizontal in-content tabs (docs/design.md "页签"). A segmented control: a
 * muted track with a raised pill for the active tab — the same raised-sheet
 * treatment the sidebar gives the current item, so tabs read as part of the
 * design language rather than a separate widget.
 *
 * Controlled (`value` + `onChange`). Follows the WAI-ARIA tabs pattern with
 * automatic activation: arrow keys move focus and select, Home/End jump to
 * the ends, and only the active tab is in the tab order.
 */
export function Tabs({ items, value, onChange, ariaLabel, className }: TabsProps) {
  const buttons = useRef<Array<HTMLButtonElement | null>>([]);

  function selectAndFocus(index: number): void {
    const target = buttons.current[index];
    const item = items[index];
    if (!target || !item) return;
    target.focus();
    onChange(item.id);
  }

  function onKeyDown(event: KeyboardEvent<HTMLButtonElement>, index: number): void {
    const last = items.length - 1;
    let next: number;
    switch (event.key) {
      case "ArrowRight":
      case "ArrowDown":
        next = index === last ? 0 : index + 1;
        break;
      case "ArrowLeft":
      case "ArrowUp":
        next = index === 0 ? last : index - 1;
        break;
      case "Home":
        next = 0;
        break;
      case "End":
        next = last;
        break;
      default:
        return;
    }
    event.preventDefault();
    selectAndFocus(next);
  }

  return (
    <div role="tablist" aria-label={ariaLabel} className={cn("nui-tabs", className)}>
      {items.map((item, index) => {
        const active = item.id === value;
        return (
          <button
            key={item.id}
            ref={(el) => {
              buttons.current[index] = el;
            }}
            type="button"
            role="tab"
            aria-selected={active}
            tabIndex={active ? 0 : -1}
            className={cn("nui-tab", "nui-interactive", active && "is-active")}
            onClick={() => onChange(item.id)}
            onKeyDown={(event) => onKeyDown(event, index)}
          >
            {item.icon}
            <span className="truncate">{item.label}</span>
          </button>
        );
      })}
    </div>
  );
}