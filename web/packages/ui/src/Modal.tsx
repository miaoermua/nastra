import { useEffect, useId, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { cn } from "./cn";

export type ModalSize = "sm" | "md" | "lg";

export interface ModalProps {
  open: boolean;
  onClose: () => void;
  /** Dialog title; rendered in the header and used as the accessible name. */
  title?: ReactNode;
  children: ReactNode;
  /** Optional action row (buttons) rendered at the bottom. */
  footer?: ReactNode;
  size?: ModalSize;
  /** Close when the backdrop is clicked. Default true. */
  dismissOnBackdrop?: boolean;
  className?: string;
}

/** Selector for elements that can receive focus inside the dialog. */
const FOCUSABLE =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/**
 * Modal dialog (docs/design.md). Rendered to `document.body` through a portal
 * so a transformed or scrolled ancestor (a window mid-animation, for example)
 * can never clip or offset it.
 *
 * Behaviour: Esc and backdrop click close it; focus moves to the first
 * focusable element on open, is trapped inside while open, and returns to the
 * element that opened it on close. `role="dialog"` + `aria-modal` +
 * `aria-labelledby` expose it to assistive tech.
 */
export function Modal({
  open,
  onClose,
  title,
  children,
  footer,
  size = "md",
  dismissOnBackdrop = true,
  className,
}: ModalProps) {
  const panel = useRef<HTMLDivElement>(null);
  const restoreFocus = useRef<HTMLElement | null>(null);
  const titleId = useId();

  // Move focus into the dialog on open; hand it back on close.
  useEffect(() => {
    if (!open) return;
    restoreFocus.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const el = panel.current;
    if (el) {
      const first = el.querySelector<HTMLElement>(FOCUSABLE);
      (first ?? el).focus();
    }
    return () => {
      restoreFocus.current?.focus();
    };
  }, [open]);

  // Esc closes; Tab is trapped inside the dialog while it is open.
  useEffect(() => {
    if (!open) return;
    function onKeyDown(event: KeyboardEvent): void {
      if (event.key === "Escape") {
        event.preventDefault();
        onClose();
        return;
      }
      if (event.key !== "Tab") return;
      const el = panel.current;
      if (!el) return;
      const focusable = Array.from(el.querySelectorAll<HTMLElement>(FOCUSABLE));
      if (focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (!first || !last) return;
      const active = document.activeElement;
      if (event.shiftKey && (active === first || active === el)) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus();
      }
    }
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  if (!open) return null;

  return createPortal(
    <div
      className="nui-modal-overlay nui-anim-fade"
      onMouseDown={(event) => {
        if (dismissOnBackdrop && event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={panel}
        role="dialog"
        aria-modal="true"
        aria-labelledby={title ? titleId : undefined}
        tabIndex={-1}
        className={cn("nui-modal", `nui-modal--${size}`, "nui-anim-sheet", className)}
      >
        {title ? (
          <div className="nui-modal-header">
            <h2 id={titleId} className="nui-modal-title">
              {title}
            </h2>
          </div>
        ) : null}
        <div className="nui-modal-body">{children}</div>
        {footer ? <div className="nui-modal-footer">{footer}</div> : null}
      </div>
    </div>,
    document.body,
  );
}