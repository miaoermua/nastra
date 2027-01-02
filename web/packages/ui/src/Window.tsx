import { useEffect, useState, type HTMLAttributes, type ReactNode } from "react";
import { cn } from "./cn";
import type { WindowMode } from "./WindowControls";

export interface AppWindowProps
  extends Omit<HTMLAttributes<HTMLDivElement>, "title" | "children"> {
  title: ReactNode;
  icon?: ReactNode;
  /** Window controls (see WindowControls). */
  controls?: ReactNode;
  /** Optional navigation rendered in the full-height chrome sidebar column. */
  nav?: ReactNode;
  navLabel?: string;
  /** Accessible labels for the sidebar collapse / expand button. */
  navCollapseLabels?: { collapse: string; expand: string };
  focused?: boolean;
  minimized?: boolean;
  /** Drop outer radius and shadow (maximized / full-screen windows). */
  flush?: boolean;
  /** Titlebar layout: classic (buttons right) or modern (traffic lights left). */
  mode?: WindowMode;
  /** Extra attributes for the draggable header element (main column). */
  titleBarProps?: HTMLAttributes<HTMLElement>;
  panelClassName?: string;
  children?: ReactNode;
}

function SidebarGlyph({ collapsed }: { collapsed: boolean }) {
  return (
    <svg
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.4}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <rect x="1.75" y="2.5" width="12.5" height="11" rx="2.25" />
      <path d="M6 2.75v10.5" />
      {collapsed ? <path d="M9 6l2 2-2 2" /> : <path d="M11 6l-2 2 2 2" />}
    </svg>
  );
}

/**
 * Desktop app window shell.
 *
 * Structure:
 *   - left sidebar column (optional, full height on chrome): window controls
 *     at its top (modern mode) + navigation list; collapsible from the header
 *   - main column: header with app icon + name + actions, followed by a 1px
 *     divider line and the inset rounded main panel
 *
 * App name / icon and the sidebar toggle live in the main column header —
 * outside the sidebar safe area and above the main panel safe area. Without
 * a sidebar, window controls join the header on the left (modern); classic
 * buttons always sit on the header's right.
 */
export function AppWindow({
  title,
  icon,
  controls,
  nav,
  navLabel,
  navCollapseLabels,
  focused = true,
  minimized = false,
  flush = false,
  mode = "modern",
  titleBarProps,
  panelClassName,
  className,
  children,
  ...props
}: AppWindowProps) {
  const mobileViewport =
    typeof window !== "undefined" && window.matchMedia("(max-width: 767px)").matches;
  const [navCollapsed, setNavCollapsed] = useState(() => mobileViewport);
  useEffect(() => {
    const media = window.matchMedia("(max-width: 767px)");
    const handleChange = (event: MediaQueryListEvent) => setNavCollapsed(event.matches);
    media.addEventListener("change", handleChange);
    return () => media.removeEventListener("change", handleChange);
  }, []);
  const { className: titleBarClassName, ...titleBarRest } = titleBarProps ?? {};
  const hasNav = Boolean(nav);
  const sidebarVisible = hasNav && !navCollapsed;
  const controlsInSidebar = mode === "modern" && sidebarVisible && !mobileViewport;
  const collapseLabel = navCollapsed
    ? (navCollapseLabels?.expand ?? "Expand sidebar")
    : (navCollapseLabels?.collapse ?? "Collapse sidebar");

  return (
    <div
      className={cn("nui-window", "nui-anim-window", flush && "nui-window--flush", className)}
      data-focused={focused ? "true" : "false"}
      data-minimized={minimized ? "true" : "false"}
      data-mode={mode}
      data-nav-collapsed={hasNav ? (navCollapsed ? "true" : "false") : undefined}
      {...props}
    >
      <div className="nui-window-layout">
        {hasNav ? (
          <aside
            className={cn("nui-window-sidebar", !sidebarVisible && "is-collapsed")}
            aria-label={navLabel}
            aria-hidden={!sidebarVisible || undefined}
            inert={!sidebarVisible || undefined}
            onClick={(event) => {
              if (mobileViewport && (event.target as HTMLElement).closest("a, button")) {
                setNavCollapsed(true);
              }
            }}
          >
            <div className="nui-window-sidebar-head">{controlsInSidebar ? controls : null}</div>
            <div className="nui-window-nav">{nav}</div>
          </aside>
        ) : null}

        <div className="nui-window-main">
          <header
            className={cn(
              "nui-window-header",
              mode === "classic" && "nui-window-header--classic",
              titleBarClassName,
            )}
            {...titleBarRest}
          >
            {mode === "modern" && !controlsInSidebar ? controls : null}
            <div className="nui-titlebar-identity">
              {icon ? <span className="nui-titlebar-icon">{icon}</span> : null}
              <span className="nui-titlebar-title">{title}</span>
              {hasNav ? (
                <button
                  type="button"
                  className="nui-headerbtn"
                  aria-label={collapseLabel}
                  title={collapseLabel}
                  aria-expanded={!navCollapsed}
                  onClick={() => setNavCollapsed((value) => !value)}
                >
                  <SidebarGlyph collapsed={navCollapsed} />
                </button>
              ) : null}
            </div>
            {mode === "classic" && controls ? (
              <div className="nui-window-actions">{controls}</div>
            ) : null}
          </header>

          <div className={cn("nui-window-panel", panelClassName)}>{children}</div>
        </div>
      </div>
    </div>
  );
}
