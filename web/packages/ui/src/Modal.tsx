import {
  useEffect,
  useId,
  useRef,
  type ReactNode,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";
import { cn } from "./cn";

export type ModalSize = "sm" | "md" | "lg";
export type ModalRole = "dialog" | "alertdialog";
export type ModalTone = "default" | "danger";

export interface ModalProps {
  open: boolean;
  onClose: () => void;
  /** Dialog title; rendered in the header and used as the accessible name. */
  title?: ReactNode;
  /** Secondary line under the title, wired up as aria-describedby. */
  description?: ReactNode;
  /** Optional leading glyph (see ConfirmDialog) shown in a round well. */
  icon?: ReactNode;
  tone?: ModalTone;
  children?: ReactNode;
  /** Optional action row (buttons) rendered at the bottom. */
  footer?: ReactNode;
  size?: ModalSize;
  /** Close when the backdrop is clicked. Default true. */
  dismissOnBackdrop?: boolean;
  /** Close on Escape. Default true. */
  closeOnEsc?: boolean;
  /** Show the header close button. Default true. */
  showClose?: boolean;
  /** Accessible label for the close button. */
  closeLabel?: string;
  role?: ModalRole;
  /** Element focused on open; defaults to the first focusable element. */
  initialFocus?: RefObject<HTMLElement | null>;
  className?: string;
}

/** Selector for elements that can receive focus inside the dialog. */
const FOCUSABLE =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/**
 * Open dialogs, in stacking order. Only the topmost one handles Escape and
 * the focus trap, so nested dialogs do not all close at once.
 */
const dialogStack: string[] = [];

/** Body scroll lock shared by every open dialog. */
let scrollLockCount = 0;
let savedBodyOverflow = "";

function lockBodyScroll(): void {
  if (scrollLockCount === 0) {
    savedBodyOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";
  }
  scrollLockCount += 1;
}

function unlockBodyScroll(): void {
  scrollLockCount = Math.max(0, scrollLockCount - 1);
  if (scrollLockCount === 0) document.body.style.overflow = savedBodyOverflow;
}

function CloseGlyph() {
  return (
    <svg
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.7}
      strokeLinecap="round"
      aria-hidden="true"
    >
      <path d="M4 4l8 8M12 4l-8 8" />
    </svg>
  );
}

/**
 * Modal dialog (docs/design.md). Rendered to `document.body` through a portal
 * so a transformed or scrolled ancestor (a window mid-animation, for example)
 * can never clip or offset it.
 *
 * Behaviour: Esc and backdrop click close it (both opt-out); focus moves to
 * `initialFocus` or the first focusable element on open, is trapped inside
 * while open, and returns to the element that opened it on close. Body scroll
 * is locked while any dialog is open, and only the topmost dialog responds to
 * Escape. `role="dialog"` / `"alertdialog"` + `aria-modal` + labelledby /
 * describedby expose it to assistive tech.
 */
export function Modal({
  open,
  onClose,
  title,
  description,
  icon,
  tone = "default",
  children,
  footer,
  size = "md",
  dismissOnBackdrop = true,
  closeOnEsc = true,
  showClose = true,
  closeLabel = "Close",
  role = "dialog",
  initialFocus,
  className,
}: ModalProps) {
  const panel = useRef<HTMLDivElement>(null);
  const restoreFocus = useRef<HTMLElement | null>(null);
  const id = useId();
  const titleId = `${id}-title`;
  const descriptionId = `${id}-description`;

  // Stack the dialog, lock scroll, move focus in; undo everything on close.
  useEffect(() => {
    if (!open) return;
    dialogStack.push(id);
    lockBodyScroll();
    restoreFocus.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const el = panel.current;
    if (el) {
      const preferred = initialFocus?.current;
      if (preferred) preferred.focus();
      else {
        // Prefer the first control in the dialog body; the header close button
        // comes first in DOM order and should not be the default landing spot.
        const body = el.querySelector<HTMLElement>(".nui-modal-body");
        const first =
          body?.querySelector<HTMLElement>(FOCUSABLE) ??
          el.querySelector<HTMLElement>(FOCUSABLE);
        (first ?? el).focus();
      }
    }
    return () => {
      const index = dialogStack.indexOf(id);
      if (index !== -1) dialogStack.splice(index, 1);
      unlockBodyScroll();
      restoreFocus.current?.focus();
    };
  }, [open, id, initialFocus]);

  // Esc closes the topmost dialog; Tab is trapped inside it while open.
  useEffect(() => {
    if (!open) return;
    function onKeyDown(event: KeyboardEvent): void {
      if (dialogStack[dialogStack.length - 1] !== id) return;
      if (event.key === "Escape") {
        if (closeOnEsc) {
          event.preventDefault();
          onClose();
        }
        return;
      }
      if (event.key !== "Tab") return;
      const el = panel.current;
      if (!el) return;
      const focusable = Array.from(el.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
        (node) => node.getClientRects().length > 0,
      );
      if (focusable.length === 0) {
        event.preventDefault();
        el.focus();
        return;
      }
      const first = focusable[0]!;
      const last = focusable[focusable.length - 1]!;
      const active = document.activeElement;
      if (event.shiftKey) {
        if (active === first || active === el || !(active instanceof Node && el.contains(active))) {
          event.preventDefault();
          last.focus();
        }
      } else if (active === last || !(active instanceof Node && el.contains(active))) {
        event.preventDefault();
        first.focus();
      }
    }
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [open, closeOnEsc, onClose, id]);

  if (!open) return null;

  const hasHeader = Boolean(title || description || icon || showClose);

  return createPortal(
    <div
      className="nui-modal-overlay nui-anim-fade"
      onMouseDown={(event) => {
        if (dismissOnBackdrop && event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={panel}
        role={role}
        aria-modal="true"
        aria-labelledby={title ? titleId : undefined}
        aria-describedby={description ? descriptionId : undefined}
        tabIndex={-1}
        className={cn("nui-modal", `nui-modal--${size}`, "nui-anim-sheet", className)}
      >
        {hasHeader ? (
          <div className="nui-modal-header">
            {icon ? (
              <span className="nui-modal-icon" data-tone={tone} aria-hidden="true">
                {icon}
              </span>
            ) : null}
            <div className="nui-modal-heading">
              {title ? (
                <h2 id={titleId} className="nui-modal-title">
                  {title}
                </h2>
              ) : null}
              {description ? (
                <p id={descriptionId} className="nui-modal-description">
                  {description}
                </p>
              ) : null}
            </div>
            {showClose ? (
              <button
                type="button"
                className="nui-modal-close"
                aria-label={closeLabel}
                title={closeLabel}
                onClick={onClose}
              >
                <CloseGlyph />
              </button>
            ) : null}
          </div>
        ) : null}
        {children !== undefined && children !== null ? (
          <div className="nui-modal-body">{children}</div>
        ) : null}
        {footer ? <div className="nui-modal-footer">{footer}</div> : null}
      </div>
    </div>,
    document.body,
  );
}
