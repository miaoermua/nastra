import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Activity, LayoutGrid, Monitor, Rocket, Settings } from "lucide-react";
import { ContextMenu, type ContextMenuItem } from "@nastra/ui";
import { useAppActions } from "../hooks/useAppActions";
import { useApps } from "../hooks/useApps";
import { useBreakpoint } from "../hooks/useBreakpoint";
import { useLauncherStore } from "../stores/useLauncherStore";
import { useShellStore } from "../stores/useShellStore";
import { useTaskbarStore } from "../stores/useTaskbarStore";
import type { ModuleKey, WindowState } from "../stores/persist";
import { NotificationBell } from "./NotificationBell";
import { TaskbarItem } from "./TaskbarItem";
import { UserMenu } from "./UserMenu";

interface MenuState {
  x: number;
  y: number;
  items: ContextMenuItem[];
}

/**
 * Left vertical taskbar, Windows 11 style (docs/design.md v0.6 "任务栏"):
 * fixed 288px column, glass background, launcher button on top, a single
 * column of icon-only app tiles (pinned apps, thin divider, running unpinned
 * windows, then minimized windows), and the notification bell + user menu
 * pinned to the bottom.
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
  const { activateWindow, closeWindow, restoreWindow, openSettings } = useAppActions();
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

  function itemMenu(key: ModuleKey, minimized: boolean, x: number, y: number) {
    const win = windowFor(key);
    const items: ContextMenuItem[] = [
      ...(minimized
        ? [
            {
              type: "action" as const,
              label: t("taskbar.restore"),
              onSelect: () => restoreWindow(key),
            },
          ]
        : []),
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
    setMenu({ x, y, items });
  }

  function appItem(key: ModuleKey) {
    const win = windowFor(key);
    const active = activeKey === key && !!win && !win.minimized;
    const label = t(`nav.${key}`);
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
        onContextMenu={(x, y) => itemMenu(key, !!win?.minimized, x, y)}
      />
    );
  }

  function minimizedItem(win: WindowState) {
    const label = t(`nav.${win.key}`);
    return (
      <TaskbarItem
        key={`min-${win.key}`}
        appId={win.key}
        label={label}
        compact={compact}
        active={false}
        running
        minimized
        onClick={() => restoreWindow(win.key)}
        onContextMenu={(x, y) => itemMenu(win.key, true, x, y)}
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
        "fixed bottom-0 left-0 top-0 z-20 flex h-full shrink-0 flex-col gap-1 border-r border-black/[0.06] bg-white/[0.72] backdrop-blur-[12px] dark:border-white/10 dark:bg-zinc-900/[0.72] " +
        (compact ? "w-16 items-center p-2" : "w-72 p-4")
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

      {/* Win11 icon rail: single column, icon only, no names. */}
      <div
        data-taskbar-rail
        className="mt-1 flex min-h-0 w-full flex-1 flex-col items-center gap-1"
      >
        <div className="flex w-full flex-col items-center gap-1">
          {pinnedApps.map((key) => appItem(key))}
        </div>

        {pinnedApps.length > 0 && runningUnpinned.length > 0 && (
          <span
            data-taskbar-divider
            aria-hidden="true"
            className="my-0.5 h-6 w-px shrink-0 bg-black/10 dark:bg-white/15"
          />
        )}

        {runningUnpinned.length > 0 && (
          <div className="flex w-full flex-col items-center gap-1">
            {runningUnpinned.map((win) => appItem(win.key))}
          </div>
        )}

        {minimizedWindows.length > 0 && (
          <>
            <span
              data-taskbar-divider
              aria-hidden="true"
              className="my-0.5 h-6 w-px shrink-0 bg-black/10 dark:bg-white/15"
            />
            <div
              data-taskbar-minimized
              className="flex w-full flex-col items-center gap-1"
            >
              {minimizedWindows.map((win) => minimizedItem(win))}
            </div>
          </>
        )}
      </div>

      {/* Bottom fixed: notification bell + user menu. */}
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
