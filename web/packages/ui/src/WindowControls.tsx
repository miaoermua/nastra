import type { ReactNode } from "react";
import { cn } from "./cn";

export type WindowMode = "classic" | "modern";

export interface WindowControlLabels {
  close: string;
  minimize: string;
  maximize: string;
  restore: string;
}

export interface WindowControlsProps {
  /**
   * `modern` = traffic-light dots on the left, `classic` = icon buttons on
   * the right. The two modes share the same theme tokens; only the titlebar
   * controls differ.
   */
  variant?: WindowMode;
  labels: WindowControlLabels;
  maximized?: boolean;
  /** Hide the maximize/restore button when the host cannot change window size. */
  showMaximize?: boolean;
  onClose?: () => void;
  onMinimize?: () => void;
  onToggleMaximize?: () => void;
}

function Glyph({ children }: { children: ReactNode }) {
  return (
    <svg
      viewBox="0 0 10 10"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.4}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {children}
    </svg>
  );
}

const GLYPHS = {
  close: (
    <Glyph>
      <path d="M2.6 2.6 7.4 7.4M7.4 2.6 2.6 7.4" />
    </Glyph>
  ),
  minimize: (
    <Glyph>
      <path d="M2.2 5h5.6" />
    </Glyph>
  ),
  maximize: (
    <Glyph>
      <path d="M2.4 2.4h5.2v5.2H2.4z" />
    </Glyph>
  ),
  restore: (
    <Glyph>
      <path d="M3.6 2.4h4v4M2.4 3.6h4v4h-4z" />
    </Glyph>
  ),
};

/**
 * Window controls in one of the two familiar layouts. Both are keyboard
 * reachable and carry explicit aria-labels; the visual variant is purely
 * presentational.
 */
export function WindowControls({
  variant = "modern",
  labels,
  maximized = false,
  showMaximize = true,
  onClose,
  onMinimize,
  onToggleMaximize,
}: WindowControlsProps) {
  const maximizeLabel = maximized ? labels.restore : labels.maximize;

  const buttons = (
    <>
      {variant === "modern" ? (
        <>
          <button
            type="button"
            className="nui-control"
            data-action="close"
            aria-label={labels.close}
            title={labels.close}
            onClick={onClose}
          >
            {GLYPHS.close}
          </button>
          <button
            type="button"
            className="nui-control"
            data-action="minimize"
            aria-label={labels.minimize}
            title={labels.minimize}
            onClick={onMinimize}
          >
            {GLYPHS.minimize}
          </button>
          {showMaximize && (
            <button
              type="button"
              className="nui-control"
              data-action="maximize"
              aria-label={maximizeLabel}
              title={maximizeLabel}
              aria-pressed={maximized}
              onClick={onToggleMaximize}
            >
              {maximized ? GLYPHS.restore : GLYPHS.maximize}
            </button>
          )}
        </>
      ) : (
        <>
          <button
            type="button"
            className="nui-winbtn"
            data-action="minimize"
            aria-label={labels.minimize}
            title={labels.minimize}
            onClick={onMinimize}
          >
            {GLYPHS.minimize}
          </button>
          {showMaximize && (
            <button
              type="button"
              className="nui-winbtn"
              data-action="maximize"
              aria-label={maximizeLabel}
              title={maximizeLabel}
              aria-pressed={maximized}
              onClick={onToggleMaximize}
            >
              {maximized ? GLYPHS.restore : GLYPHS.maximize}
            </button>
          )}
          <button
            type="button"
            className="nui-winbtn"
            data-action="close"
            aria-label={labels.close}
            title={labels.close}
            onClick={onClose}
          >
            {GLYPHS.close}
          </button>
        </>
      )}
    </>
  );

  return (
    <div
      className={cn(variant === "modern" ? "nui-controls" : "nui-classic-controls")}
      role="group"
    >
      {buttons}
    </div>
  );
}
