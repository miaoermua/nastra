import type { HTMLAttributes } from "react";
import { cn } from "./cn";

/** Vertical navigation list shown on the window chrome (sidebar nav). */
export function SidebarNav({ className, ...props }: HTMLAttributes<HTMLElement>) {
  return <nav className={cn("nui-nav", className)} {...props} />;
}

/** Class string for a sidebar link; active items get the raised sheet look. */
export function navItemClass(active?: boolean, className?: string): string {
  return cn("nui-nav-item", "nui-interactive", active && "is-active", className);
}
