import { cn } from "./cn";

export interface SwitchProps {
  checked: boolean;
  onChange: (next: boolean) => void;
  /** Accessible name; the visible label usually sits next to the switch. */
  label: string;
  disabled?: boolean;
}

/** On/off toggle (role="switch"); same look and motion across settings pages. */
export function Switch({ checked, onChange, label, disabled }: SwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={cn(
        "nui-interactive relative inline-flex h-5 w-9 shrink-0 items-center rounded-full",
        "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--nastra-color-accent)] focus-visible:ring-offset-1",
        "disabled:pointer-events-none disabled:opacity-50",
        checked ? "bg-[var(--nastra-color-accent)]" : "bg-[var(--nastra-color-idle-control)]",
      )}
    >
      <span
        className={cn(
          "inline-block h-4 w-4 rounded-full bg-white shadow-sm",
          "transition-transform duration-[var(--nastra-duration-base)] ease-nui-emphasized",
          // Track is 36px wide with a 16px knob: 2px inset on both ends, so
          // the checked knob travels to 18px (not 16px, which left 4px right).
          checked ? "translate-x-[18px]" : "translate-x-0.5",
        )}
      />
    </button>
  );
}
