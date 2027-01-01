import { useTranslation } from "react-i18next";
import { cn } from "@nastra/ui";
import { AppIcon } from "./AppIcon";

export interface TaskbarItemProps {
  appId: string;
  /** Display name shown in the hover tooltip (never rendered inline). */
  label: string;
  /** Focused window: long, bright indicator bar. */
  active: boolean;
  /** Any open window (pinned or not): short indicator bar. */
  running: boolean;
  minimized?: boolean;
  compact?: boolean;
  onClick: () => void;
  onContextMenu: (x: number, y: number) => void;
}

/**
 * Windows 11-style taskbar entry (docs/design.md v0.6 "任务栏"): a single
 * icon with no inline name, a small horizontal indicator under the icon
 * (short = running, long = focused) and a hover tooltip with the app name
 * and a preview tile.
 */
export function TaskbarItem({
  appId,
  label,
  active,
  running,
  minimized = false,
  compact = false,
  onClick,
  onContextMenu,
}: TaskbarItemProps) {
  const { t } = useTranslation();
  const indicator = active ? "long" : running ? "short" : "none";
  const size = compact ? 32 : 36;

  return (
    <div className="group relative">
      <button
        type="button"
        data-taskbar-item={appId}
        data-running={running ? "true" : "false"}
        data-focused={active ? "true" : "false"}
        data-minimized={minimized ? "true" : "false"}
        data-indicator={indicator}
        aria-label={label}
        aria-current={active ? "page" : undefined}
        onClick={onClick}
        onContextMenu={(event) => {
          event.preventDefault();
          event.stopPropagation();
          onContextMenu(event.clientX, event.clientY);
        }}
        className={cn(
          "relative flex h-12 w-12 items-center justify-center rounded-xl transition-all duration-150",
          "hover:-translate-y-0.5 hover:bg-black/[0.06] dark:hover:bg-white/[0.08]",
          active && "bg-black/[0.07] dark:bg-white/[0.1]",
          minimized && "opacity-60",
        )}
      >
        <AppIcon appId={appId} label={label} size={size} />
        {indicator !== "none" && (
          <span
            data-taskbar-indicator={indicator}
            aria-hidden="true"
            className={cn(
              "absolute bottom-0.5 left-1/2 h-0.5 -translate-x-1/2 rounded-full bg-primary transition-all duration-200",
              indicator === "long" ? "w-6" : "w-2",
              minimized && "opacity-50",
            )}
          />
        )}
      </button>

      {/* Hover tooltip: app name + preview tile, to the right of the icon. */}
      <span
        role="tooltip"
        data-taskbar-tooltip={appId}
        className="pointer-events-none absolute left-full top-1/2 z-50 ml-3 flex -translate-y-1/2 items-center gap-2 whitespace-nowrap rounded-lg border border-black/10 bg-white/95 px-2 py-1.5 text-[11px] font-medium text-zinc-800 opacity-0 shadow-lg backdrop-blur-xl transition-opacity duration-100 group-hover:opacity-100 group-focus-within:opacity-100 dark:border-white/10 dark:bg-zinc-900/95 dark:text-zinc-100"
      >
        <AppIcon appId={appId} label={label} size={20} />
        <span>
          {label}
          {minimized ? ` · ${t("taskbar.minimizedTag")}` : ""}
        </span>
      </span>
    </div>
  );
}
