import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Activity,
  LayoutGrid,
  Maximize2,
  Monitor,
  Rocket,
  Settings,
} from "lucide-react";
import { ContextMenu, type ContextMenuItem } from "@nastra/ui";
import { useAppActions } from "../hooks/useAppActions";
import { useApps } from "../hooks/useApps";
import { useBreakpoint } from "../hooks/useBreakpoint";
import { useLauncherStore } from "../stores/useLauncherStore";
import { useShellStore } from "../stores/useShellStore";
import { useTaskbarStore } from "../stores/useTaskbarStore";
import type { ModuleKey, WindowState } from "../stores/persist";
import { AppIcon } from "./AppIcon";
import { NotificationBell } from "./NotificationBell";
import { UserMenu } from "./UserMenu";

interface MenuState {
  x: number;
  y: number;
  items: ContextMenuItem[];
}

/** One vertical taskbar entry: colour tile, label (full mode) and state indicators. */
function TaskbarItem({
  appId,
  label,
  compact,
  active,
  running,
  minimized,
  onClick,
  onContextMenu,
  trailing,
}: {
  appId: string;
  label: string;
  compact: boolean;
  active: boolean;
  running: boolean;
  minimized?: boolean;
  onClick: () => void;
  onContextMenu: (x: number, y: number) => void;
  trailing?: React.ReactNode;
}) {
  return (
    <button
      type="button"
      data-taskbar-item={appId}
      title={label}
      aria-current={active ? "page" : undefined}
      onClick={onClick}
      onContextMenu={(event) => {
        event.preventDefault();
        event.stopPropagation();
        onContextMenu(event.clientX, event.clientY);
      }}
      className={
        "group relative flex w-full items-center gap-2.5 rounded-xl px-2.5 py-2 text-xs transition-all duration-150 " +
        "hover:-translate-y-0.5 hover:bg-black/[0.05] hover:shadow-sm dark:hover:bg-white/[0.07] " +
        (active ? "bg-black/[0.07] font-medium dark:bg-white/[0.09] " : "") +
        (compact ? "justify-center px-0 py-2 " : "") +
        (minimized ? "opacity-75 " : "")
      }
    >
      <AppIcon appId={appId} label={label} size={compact ? 30 : 34} />
      {!compact && (
        <span className="min-w-0 flex-1 truncate text-left">{label}</span>
      )}
      {!compact && trailing}
      {/* Running indicator dot, focused window bar (docs/design.md). */}
      {running && !active && (
        <span
          data-running-dot
          aria-hidden="true"
          className={
            "h-1.5 w-1.5 shrink-0 rounded-full bg-emerald-500 " +
            (compact ? "absolute bottom-1 right-1" : "")
          }
        />
      )}
      {active && (
        <span
          data-focus-bar
          aria-hidden="true"
          className={
            "rounded-full bg-emerald-500 " +
            (compact
              ? "absolute bottom-0.5 left-1/2 h-0.5 w-4 -translate-x-1/2"
              : "h-0.5 w-4 shrink-0")
          }
        />
      )}
    </button>
  );
}

/**
 * Left vertical taskbar (docs/design.md "左侧垂直任务栏"): launcher button,
 * pinned apps, running unpinned windows, minimized windows, and the user
 * avatar pinned to the bottom. Collapses to a 64px icon rail between 768px
 * and 1023px; hidden on mobile in favour of the bottom tab bar.
 */
export function Taskbar() {
  const { t } = useTranslation();
  const breakpoint = useBreakpoint();
  const compact = breakpoint === "compact";
  const { apps } = useApps();
  const { pinned, order, isPinned, togglePinned } = useTaskbarStore();
  const windows = useShellStore((state) => state.windows);
  const activeKey = useShellStore((state) => state.activeKey);
  const openProperties = useShellStore((state) => state.openProperties);
  const openLauncher = useLauncherStore((state) => state.openLauncher);
  const setResourceMonitorOpen = useShellStore((state) => state.setResourceMonitorOpen);
  const { activateWindow, closeWindow, restoreWindow, openSettings } =
    useAppActions();
  const [menu, setMenu] = useState<MenuState | null>(null);

  const pinnedIds = order
    .filter((id) => pinned.includes(id))
    .concat(pinned.filter((id) => !order.includes(id)));
  const pinnedApps = pinnedIds.filter((id): id is ModuleKey =>
    (apps as string[]).includes(id),
  );
  const runningUnpinned = windows.filter((win) => !isPinned(win.key));
  const minimizedWindows = windows.filter((win) => win.minimized);
  const windowFor = (key: ModuleKey): WindowState | undefined =>
    windows.find((win) => win.key === key);

  function itemMenu(key: ModuleKey, label: string, x: number, y: number) {
    const win = windowFor(key);
    const items: ContextMenuItem[] = [
      {
        type: "action",
        label: isPinned(key) ? t("taskbar.unpin") : t("taskbar.pin"),
        onSelect: () => togglePinned(key),
      },
      {
        type: "action",
        label: t("taskbar.close"),
        disabled: !win,
        onSelect: () => closeWindow(key),
      },
      { type: "separator" },
      {
        type: "action",
        label: t("taskbar.properties"),
        onSelect: () => openProperties(key),
      },
    ];
    void label;
    setMenu({ x, y, items });
  }

  function appRow(key: ModuleKey, label: string) {
    const win = windowFor(key);
    const active = activeKey === key && !!win && !win.minimized;
    return (
      <TaskbarItem
        key={key}
        appId={key}
        label={label}
        compact={compact}
        active={active}
        running={!!win}
        minimized={win?.minimized}
        onClick={() => activateWindow(key)}
        onContextMenu={(x, y) => itemMenu(key, label, x, y)}
      />
    );
  }

  return (
    <aside
      aria-label={t("taskbar.label")}
      onContextMenu={(event) => {
        if (event.target !== event.currentTarget) return;
        event.preventDefault();
        setMenu({
          x: event.clientX,
          y: event.clientY,
          items: [
            {
              type: "action",
              label: t("desktop.resourceMonitor"),
              onSelect: () => setResourceMonitorOpen(true),
            },
            {
              type: "action",
              label: t("nav.settings"),
              onSelect: () => openSettings("overview"),
            },
          ],
        });
      }}
      className={
        "flex h-full shrink-0 flex-col gap-1 border-r border-black/[0.06] bg-white/[0.72] backdrop-blur-[12px] dark:border-white/10 dark:bg-zinc-900/[0.72] " +
        (compact ? "w-16 items-center p-2" : "w-[280px] p-4")
      }
    >
      <button
        type="button"
        data-taskbar-launcher
        onClick={openLauncher}
        aria-label={t("taskbar.launcher")}
        title={t("taskbar.launcher")}
        className={
          "flex w-full items-center gap-2 rounded-xl border border-black/[0.06] bg-white/60 px-3 py-2 text-xs text-zinc-600 transition-all hover:-translate-y-0.5 hover:bg-white/80 hover:shadow-sm dark:border-white/10 dark:bg-white/5 dark:text-zinc-300 dark:hover:bg-white/10 " +
          (compact ? "justify-center px-0" : "")
        }
      >
        <Rocket size={compact ? 18 : 14} strokeWidth={2} />
        {!compact && <span className="flex-1 text-left">{t("taskbar.launcher")}</span>}
        {!compact && (
          <kbd className="rounded border border-black/10 px-1 font-mono text-[9px] dark:border-white/15">
            {t("topbar.searchShortcut")}
          </kbd>
        )}
      </button>

      <div className="flex w-full flex-col gap-1">
        {!compact && pinnedApps.length > 0 && (
          <h2 className="px-2 pb-0.5 pt-1 text-[10px] font-medium uppercase tracking-wide text-zinc-500">
            {t("taskbar.pinned")}
          </h2>
        )}
        {pinnedApps.map((key) => appRow(key, t(`nav.${key}`)))}
      </div>

      <div className="mx-auto h-6 w-px shrink-0 bg-black/10 dark:bg-white/15" />

      <div className="flex w-full flex-col gap-1">
        {!compact && runningUnpinned.length > 0 && (
          <h2 className="px-2 pb-0.5 text-[10px] font-medium uppercase tracking-wide text-zinc-500">
            {t("taskbar.running")}
          </h2>
        )}
        {runningUnpinned.map((win) => appRow(win.key, t(`nav.${win.key}`)))}
        {windows.length === 0 && !compact && (
          <p className="px-2 py-1 text-[10px] text-zinc-400">{t("taskbar.noRunning")}</p>
        )}
      </div>

      {minimizedWindows.length > 0 && (
        <div className="flex min-h-0 w-full flex-col gap-1">
          {!compact && (
            <h2 className="px-2 pb-0.5 pt-1 text-[10px] font-medium uppercase tracking-wide text-zinc-500">
              {t("taskbar.minimized")}
            </h2>
          )}
          <div className="min-h-0 overflow-auto">
            {minimizedWindows.map((win) => (
              <div
                key={win.key}
                data-minimized-window={win.key}
                className="flex w-full items-center gap-2 rounded-xl px-2 py-1.5 hover:bg-black/[0.05] dark:hover:bg-white/[0.07]"
              >
                <button
                  type="button"
                  onClick={() => restoreWindow(win.key)}
                  title={t(`nav.${win.key}`)}
                  aria-label={t("taskbar.restore")}
                  className="flex min-w-0 flex-1 items-center gap-2 text-xs"
                >
                  <AppIcon appId={win.key} label={t(`nav.${win.key}`)} size={compact ? 28 : 32} />
                  {!compact && (
                    <span className="min-w-0 flex-1 truncate text-left">
                      {t(`nav.${win.key}`)}
                    </span>
                  )}
                </button>
                <button
                  type="button"
                  onClick={() => restoreWindow(win.key)}
                  aria-label={t("taskbar.restore")}
                  className="text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
                >
                  <Maximize2 size={12} strokeWidth={2} />
                </button>
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Bottom-left fixed: notifications + user menu (docs/design.md). */}
      <div
        className={
          "mt-auto flex w-full gap-1 pt-2 " +
          (compact ? "flex-col items-center gap-2" : "items-center")
        }
      >
        <div className="flex shrink-0 items-center justify-center">
          <NotificationBell />
        </div>
        <div className="min-w-0 flex-1">
          <UserMenu direction="up" showName={!compact} />
        </div>
      </div>

      {menu && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          items={menu.items}
          onClose={() => setMenu(null)}
        />
      )}
    </aside>
  );
}

/** Bottom 4-tab navigation for mobile (<768px): desktop · apps · resources · settings. */
export function MobileTabBar() {
  const { t } = useTranslation();
  const activeKey = useShellStore((state) => state.activeKey);
  const launcherOpen = useLauncherStore((state) => state.open);
  const openLauncher = useLauncherStore((state) => state.openLauncher);
  const closeLauncher = useLauncherStore((state) => state.closeLauncher);
  const minimizeAll = useShellStore((state) => state.minimizeAll);
  const setResourceMonitorOpen = useShellStore((state) => state.setResourceMonitorOpen);
  const resourceOpen = useShellStore((state) => state.resourceMonitorOpen);
  const { activateWindow } = useAppActions();

  const tabs = [
    {
      id: "desktop",
      label: t("mobile.desktop"),
      icon: Monitor,
      active: activeKey === null && !launcherOpen,
      onSelect: () => {
        closeLauncher();
        minimizeAll();
      },
    },
    {
      id: "apps",
      label: t("mobile.apps"),
      icon: LayoutGrid,
      active: launcherOpen,
      onSelect: () => openLauncher(),
    },
    {
      id: "resources",
      label: t("mobile.resources"),
      icon: Activity,
      active: resourceOpen,
      onSelect: () => setResourceMonitorOpen(true),
    },
    {
      id: "settings",
      label: t("mobile.settings"),
      icon: Settings,
      active: activeKey === "settings",
      onSelect: () => activateWindow("settings"),
    },
  ];

  return (
    <nav
      aria-label={t("taskbar.label")}
      className="grid h-14 shrink-0 grid-cols-4 border-t border-black/[0.06] bg-white/[0.82] backdrop-blur-[12px] dark:border-white/10 dark:bg-zinc-900/[0.82]"
    >
      {tabs.map((tab) => {
        const Icon = tab.icon;
        return (
          <button
            key={tab.id}
            type="button"
            data-mobile-tab={tab.id}
            aria-current={tab.active ? "page" : undefined}
            onClick={tab.onSelect}
            className={
              "flex flex-col items-center justify-center gap-0.5 text-[10px] transition-colors " +
              (tab.active
                ? "font-medium text-zinc-900 dark:text-zinc-50"
                : "text-zinc-500 hover:text-zinc-800 dark:hover:text-zinc-200")
            }
          >
            <Icon size={18} strokeWidth={2} />
            {tab.label}
          </button>
        );
      })}
    </nav>
  );
}
