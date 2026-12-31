import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import { ContextMenu, type ContextMenuItem } from "@nastra/ui";
import { useApiClient, type ModuleSummary } from "@nastra/api";
import {
  useWindowStore,
  type ModuleKey,
  type OpenMode,
} from "../store";
import { ALL_MODULE_KEYS } from "./moduleIcons";
import { AppIcon } from "./AppIcon";
import { Widgets } from "./Widgets";

interface MenuState {
  x: number;
  y: number;
  items: ContextMenuItem[];
}

/** Module states whose icons appear on the desktop (docs/design.md). */
const VISIBLE_STATES = new Set(["active", "external", "degraded"]);

export function Desktop() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const api = useApiClient();
  const {
    windows,
    openModes,
    hiddenIcons,
    iconOrder,
    openWindow,
    closeWindow,
    setOpenMode,
    hideIcon,
    setIconOrder,
    setResourceMonitorOpen,
  } = useWindowStore();
  const [menu, setMenu] = useState<MenuState | null>(null);
  const [selected, setSelected] = useState<ModuleKey | null>(null);
  const gridRef = useRef<HTMLDivElement>(null);
  const dragKey = useRef<ModuleKey | null>(null);

  const modulesQuery = useQuery({
    queryKey: ["modules"],
    queryFn: ({ signal }) => api.get<ModuleSummary[]>("/api/v1/modules", undefined, signal),
    retry: 0,
  });

  // Icons follow enabled modules; with no backend reachable, show everything
  // so the desktop stays usable (docs/design.md fallback).
  const enabled: ModuleKey[] = modulesQuery.data
    ? ALL_MODULE_KEYS.filter((key) => {
        const m = modulesQuery.data.find((entry) => entry.id === key);
        return m === undefined || VISIBLE_STATES.has(m.state);
      })
    : ALL_MODULE_KEYS;

  const icons: ModuleKey[] =
    iconOrder === null
      ? enabled.filter((key) => !hiddenIcons.includes(key))
      : [
          ...iconOrder.filter((key) => enabled.includes(key) && !hiddenIcons.includes(key)),
          ...enabled.filter((key) => !iconOrder.includes(key) && !hiddenIcons.includes(key)),
        ];

  function openApp(key: ModuleKey) {
    const mode: OpenMode = openModes[key] ?? "window";
    if (mode === "tab") {
      window.open(`/app/${key}`, "_blank");
      return;
    }
    openWindow(key, t(`nav.${key}`));
    navigate(`/app/${key}`);
  }

  function openAs(key: ModuleKey, mode: OpenMode) {
    setOpenMode(key, mode);
    if (mode === "tab") {
      window.open(`/app/${key}`, "_blank");
      return;
    }
    openWindow(key, t(`nav.${key}`));
    navigate(`/app/${key}`);
  }

  function iconMenu(key: ModuleKey, x: number, y: number) {
    const isOpen = windows.some((w) => w.key === key);
    setMenu({
      x,
      y,
      items: [
        { type: "action", label: t("desktop.open"), onSelect: () => openApp(key) },
        { type: "action", label: t("desktop.openEmbedded"), onSelect: () => openAs(key, "window") },
        { type: "action", label: t("desktop.openTab"), onSelect: () => openAs(key, "tab") },
        ...(isOpen
          ? [{ type: "action" as const, label: t("desktop.closeWindow"), onSelect: () => closeWindow(key) }]
          : []),
        { type: "separator" },
        { type: "action", label: t("desktop.hideIcon"), onSelect: () => hideIcon(key) },
      ],
    });
  }

  function openWallpaperSettings() {
    openWindow("settings", t("nav.settings"));
    navigate("/app/settings/desktop");
  }

  function blankMenu(x: number, y: number) {
    setMenu({
      x,
      y,
      items: [
        { type: "action", label: t("desktop.refresh"), onSelect: () => void modulesQuery.refetch() },
        { type: "action", label: t("desktop.changeWallpaper"), onSelect: openWallpaperSettings },
        { type: "action", label: t("desktop.resourceMonitor"), onSelect: () => setResourceMonitorOpen(true) },
        { type: "separator" },
        { type: "action", label: t("nav.settings"), onSelect: () => openApp("settings") },
      ],
    });
  }

  function onKeyDown(event: React.KeyboardEvent) {
    if (icons.length === 0) return;
    const index = selected ? icons.indexOf(selected) : -1;
    switch (event.key) {
      case "ArrowRight":
      case "ArrowDown":
        event.preventDefault();
        setSelected(icons[(index + 1) % icons.length] ?? icons[0] ?? null);
        break;
      case "ArrowLeft":
      case "ArrowUp":
        event.preventDefault();
        setSelected(icons[(index - 1 + icons.length) % icons.length] ?? icons[0] ?? null);
        break;
      case "Enter":
        if (selected) {
          event.preventDefault();
          openApp(selected);
        }
        break;
      case "Escape":
        setSelected(null);
        break;
      default:
        break;
    }
  }

  function reorder(dragged: ModuleKey, target: ModuleKey) {
    if (dragged === target) return;
    const order = [...(iconOrder ?? icons)];
    const from = order.indexOf(dragged);
    const to = order.indexOf(target);
    if (from < 0 || to < 0) return;
    order.splice(from, 1);
    order.splice(to, 0, dragged);
    setIconOrder(order);
  }

  return (
    <div className="flex h-full">
      <div
        ref={gridRef}
        tabIndex={0}
        onKeyDown={onKeyDown}
        onClick={() => setSelected(null)}
        onContextMenu={(event) => {
          event.preventDefault();
          blankMenu(event.clientX, event.clientY);
        }}
        className="grid flex-1 content-start gap-5 overflow-auto p-6 outline-none [grid-template-columns:repeat(auto-fill,96px)]"
      >
        {icons.map((key) => {
          const isSelected = selected === key;
          return (
            <button
              key={key}
              type="button"
              draggable
              onDragStart={() => {
                dragKey.current = key;
              }}
              onDragOver={(event) => event.preventDefault()}
              onDrop={(event) => {
                event.preventDefault();
                if (dragKey.current) reorder(dragKey.current, key);
                dragKey.current = null;
              }}
              onClick={(event) => {
                event.stopPropagation();
                setSelected(key);
              }}
              onDoubleClick={() => openApp(key)}
              onContextMenu={(event) => {
                event.preventDefault();
                event.stopPropagation();
                setSelected(key);
                iconMenu(key, event.clientX, event.clientY);
              }}
              className={
                "flex h-24 w-24 flex-col items-center justify-center gap-1.5 rounded-lg p-2 " +
                (isSelected
                  ? "bg-zinc-200 ring-1 ring-zinc-400 dark:bg-zinc-700 dark:ring-zinc-500"
                  : "hover:bg-zinc-100 dark:hover:bg-zinc-800")
              }
            >
              <AppIcon
                appId={key}
                size={48}
                strokeWidth={1.5}
                className="h-12 w-12 text-zinc-700 dark:text-zinc-300"
              />
              <span className="w-full truncate text-center text-xs text-zinc-600 dark:text-zinc-400">
                {t(`nav.${key}`)}
              </span>
            </button>
          );
        })}
      </div>
      <Widgets />
      {menu && (
        <ContextMenu x={menu.x} y={menu.y} items={menu.items} onClose={() => setMenu(null)} />
      )}
    </div>
  );
}