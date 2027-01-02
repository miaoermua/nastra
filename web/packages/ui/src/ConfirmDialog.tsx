import { useRef, type ReactNode } from "react";
import { Button } from "./Button";
import { Modal, type ModalSize, type ModalTone } from "./Modal";

export interface ConfirmDialogProps {
  open: boolean;
  title: ReactNode;
  /** One or two sentences stating what will happen. */
  description?: ReactNode;
  confirmLabel: string;
  cancelLabel: string;
  onConfirm: () => void;
  /** Cancels / dismisses the dialog; ignored while `busy`. */
  onClose: () => void;
  /** `danger` tints the icon and confirm button for destructive actions. */
  tone?: ModalTone;
  /** While true the dialog cannot be dismissed and the confirm button is locked. */
  busy?: boolean;
  /** Leading glyph; defaults to a warning triangle for `danger`. */
  icon?: ReactNode;
  size?: ModalSize;
}

function WarnGlyph() {
  return (
    <svg
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.5}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M8 2.3 14.4 13.2H1.6L8 2.3Z" />
      <path d="M8 6.3v3.2" />
      <path d="M8 11.5h.01" strokeWidth={2} />
    </svg>
  );
}

/**
 * Confirmation dialog built on `Modal` (`role="alertdialog"`).
 *
 * Destructive confirmations never confirm on a stray Enter: the initial focus
 * lands on Cancel, the backdrop does not dismiss, and `busy` freezes the whole
 * dialog while the action runs.
 */
export function ConfirmDialog({
  open,
  title,
  description,
  confirmLabel,
  cancelLabel,
  onConfirm,
  onClose,
  tone = "default",
  busy = false,
  icon,
  size = "sm",
}: ConfirmDialogProps) {
  const cancelRef = useRef<HTMLButtonElement>(null);

  function guardedClose(): void {
    if (!busy) onClose();
  }

  const glyph = icon ?? (tone === "danger" ? <WarnGlyph /> : undefined);

  return (
    <Modal
      open={open}
      onClose={guardedClose}
      role="alertdialog"
      size={size}
      title={title}
      description={description}
      icon={glyph}
      tone={tone}
      dismissOnBackdrop={false}
      closeOnEsc={!busy}
      showClose={!busy}
      closeLabel={cancelLabel}
      initialFocus={cancelRef}
      footer={
        <>
          <Button
            ref={cancelRef}
            size="sm"
            variant="secondary"
            onClick={guardedClose}
            disabled={busy}
          >
            {cancelLabel}
          </Button>
          <Button
            size="sm"
            variant={tone === "danger" ? "danger" : "default"}
            onClick={onConfirm}
            disabled={busy}
            aria-busy={busy || undefined}
          >
            {confirmLabel}
          </Button>
        </>
      }
    />
  );
}
