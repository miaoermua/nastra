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
  onClick: () => void;
  onContextMenu: (x: number, y: number) => void;
}

/**
 * Taskbar entry (docs/design.md "任务栏"): a single 48px icon tile with no
 * inline name, a small indicator line under the icon (short = running,
 * long = focused) and a hover tooltip with the app name and a preview tile.
 */
export function TaskbarItem({
  appId,
  label,
  active,
  running,
  minimized = false,
  onClick,
  onContextMenu,
}: TaskbarItemProps) {
  const { t } = useTranslation();
  const indicator = active ? "long" : running ? "short" : "none";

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
          "nui-interactive nui-pressable relative flex h-12 w-12 items-center justify-center rounded-nui-lg",
          "hover:-translate-y-0.5 hover:bg-[var(--nastra-color-surface-hover)]",
          active && "bg-[var(--nastra-color-surface-hover)]",
          minimized && "opacity-60",
        )}
      >
        <AppIcon appId={appId} label={label} size={36} />
        {indicator !== "none" && (
          <span
            data-taskbar-indicator={indicator}
            aria-hidden="true"
            className={cn(
              "absolute bottom-0.5 left-1/2 h-0.5 -translate-x-1/2 rounded-full bg-primary transition-all duration-200 ease-nui-standard",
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
        className="nui-glass-strong pointer-events-none absolute left-full top-1/2 z-50 ml-3 flex -translate-y-1/2 items-center gap-2 whitespace-nowrap rounded-nui-md border border-nui-border px-2 py-1.5 text-[11px] font-medium text-nui-text opacity-0 shadow-nui-menu transition-opacity duration-100 ease-nui-standard group-hover:opacity-100 group-focus-within:opacity-100"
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
