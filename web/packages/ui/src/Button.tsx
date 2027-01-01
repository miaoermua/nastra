import { forwardRef, type ButtonHTMLAttributes } from "react";
import { cn } from "./cn";

export type ButtonVariant = "default" | "secondary" | "danger" | "ghost";
export type ButtonSize = "sm" | "md";

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
}

const variantClasses: Record<ButtonVariant, string> = {
  default:
    "bg-[var(--nastra-color-action)] text-[var(--nastra-color-action-contrast)] hover:bg-[var(--nastra-color-action-hover)]",
  secondary:
    "border border-nui-border bg-nui-surface-muted text-nui-text hover:border-nui-border-strong",
  danger:
    "bg-[var(--nastra-color-danger)] text-white hover:bg-[var(--nastra-color-danger-hover)]",
  ghost:
    "bg-transparent text-nui-text-muted hover:bg-[var(--nastra-color-surface-hover)] hover:text-nui-text",
};

const sizeClasses: Record<ButtonSize, string> = {
  sm: "h-7 px-2.5 text-xs",
  md: "h-9 px-4 text-sm",
};

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(
  ({ className, variant = "default", size = "md", type = "button", ...props }, ref) => (
    <button
      ref={ref}
      type={type}
      className={cn(
        "nui-interactive nui-pressable inline-flex items-center justify-center gap-1.5 rounded-nui-sm font-medium",
        "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--nastra-color-accent)] focus-visible:ring-offset-1 focus-visible:ring-offset-[var(--nastra-color-surface)]",
        "disabled:pointer-events-none disabled:opacity-50",
        variantClasses[variant],
        sizeClasses[size],
        className,
      )}
      {...props}
    />
  ),
);
Button.displayName = "Button";
