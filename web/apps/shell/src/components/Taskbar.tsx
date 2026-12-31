import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";
import { Activity, Minus, X } from "lucide-react";
import { ContextMenu, type ContextMenuItem } from "@nastra/ui";
import { useWindowStore, type ModuleKey } from "../store";
import { MODULE_ICONS } from "./moduleIcons";

interface MenuState {
  x: number;
  y: number;
  items: ContextMenuItem[];
}

/** Bottom taskbar: running windows plus the task manager entry (docs/design.md). */
export function Taskbar() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const {
    windows,
    activeKey,
    minimizeWindow,
    restoreWindow,
    closeWindow,
    setActive,
    setResourceMonitorOpen,
  } = useWindowStore();
  const [menu, setMenu] = useState<MenuState | null>(null);

  function activate(key: ModuleKey) {
    setActive(key);
    navigate(`/app/${key}`);
  }

  function itemMenu(key: ModuleKey, x: number, y: number) {
    const win = windows.find((w) => w.key === key);
    if (!win) return;
    setMenu({
      x,
      y,
      items: [
        {
          type: "action",
          label: win.minimized ? t("taskbar.restore") : t("taskbar.minimize"),
          onSelect: () => (win.minimized ? restoreWindow(key) : minimizeWindow(key)),
        },
        { type: "action", label: t("taskbar.close"), onSelect: () => closeWindow(key) },
      ],
    });
  }

  function blankMenu(x: number, y: number) {
    setMenu({
      x,
      y,
      items: [
        { type: "action", label: t("desktop.resourceMonitor"), onSelect: () => setResourceMonitorOpen(true) },
        { type: "separator" },
        { type: "action", label: t("nav.settings"), onSelect: () => activate("settings") },
      ],
    });
  }

  return (
    <div
      onContextMenu={(event) => {
        event.preventDefault();
        blankMenu(event.clientX, event.clientY);
      }}
      className="flex h-10 shrink-0 items-center gap-1 border-t border-zinc-200 bg-zinc-50 px-2 dark:border-zinc-800 dark:bg-zinc-900"
    >
      {windows.map((win) => {
        const Icon = MODULE_ICONS[win.key];
        const isActive = activeKey === win.key && !win.minimized;
        return (
          <div
            key={win.key}
            onClick={() => activate(win.key)}
            onContextMenu={(event) => {
              event.preventDefault();
              event.stopPropagation();
              itemMenu(win.key, event.clientX, event.clientY);
            }}
            className={
              "flex h-8 cursor-default items-center gap-1.5 rounded-md px-2 text-xs " +
              (isActive
                ? "bg-zinc-200 dark:bg-zinc-700"
                : "text-zinc-600 hover:bg-zinc-100 dark:text-zinc-400 dark:hover:bg-zinc-800")
            }
          >
            <Icon size={16} strokeWidth={2} />
            <span className="max-w-32 truncate">{win.title}</span>
            <button
              type="button"
              aria-label={win.minimized ? t("taskbar.restore") : t("taskbar.minimize")}
              onClick={(event) => {
                event.stopPropagation();
                if (win.minimized) restoreWindow(win.key);
                else minimizeWindow(win.key);
              }}
              className="text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
            >
              <Minus size={14} strokeWidth={2} />
            </button>
            <button
              type="button"
              aria-label={t("taskbar.close")}
              onClick={(event) => {
                event.stopPropagation();
                closeWindow(win.key);
              }}
              className="text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
            >
              <X size={14} strokeWidth={2} />
            </button>
          </div>
        );
      })}
      <button
        type="button"
        onClick={() => setResourceMonitorOpen(true)}
        title={t("desktop.resourceMonitor")}
        aria-label={t("desktop.resourceMonitor")}
        className="ml-auto flex h-8 w-8 items-center justify-center rounded-md text-zinc-500 hover:bg-zinc-200 dark:hover:bg-zinc-800"
      >
        <Activity size={16} strokeWidth={2} />
      </button>
      {menu && (
        <ContextMenu x={menu.x} y={menu.y} items={menu.items} onClose={() => setMenu(null)} />
      )}
    </div>
  );
}