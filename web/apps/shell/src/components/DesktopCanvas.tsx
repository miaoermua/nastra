import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ContextMenu, type ContextMenuItem } from "@nastra/ui";
import { useAppActions } from "../hooks/useAppActions";
import { useApps } from "../hooks/useApps";
import { useBreakpoint } from "../hooks/useBreakpoint";
import { useShellStore } from "../stores/useShellStore";
import { useTaskbarStore } from "../stores/useTaskbarStore";
import type { ModuleKey } from "../stores/persist";
import { AppIcon } from "./AppIcon";
import { Widgets } from "./Widgets";

interface MenuState {
  x: number;
  y: number;
  items: ContextMenuItem[];
}

/**
 * Desktop canvas (docs/design.md "桌面画布与图标网格"): fixed wallpaper shows
 * through, icons flow in columns of 8, each a rounded-2xl tile with a stable
 * colour block; right-click offers wallpaper/arrange/visibility actions.
 */
export function DesktopCanvas() {
  const { t } = useTranslation();
  const mobile = useBreakpoint() === "mobile";
  const { apps, refetch } = useApps();
  const desktop = useShellStore((state) => state.desktop);
  const windows = useShellStore((state) => state.windows);
  const setIconHidden = useShellStore((state) => state.setIconHidden);
  const setIconOrder = useShellStore((state) => state.setIconOrder);
  const resetIconOrder = useShellStore((state) => state.resetIconOrder);
  const setShowIcons = useShellStore((state) => state.setShowIcons);
  const setOpenMode = useShellStore((state) => state.setOpenMode);
  const openProperties = useShellStore((state) => state.openProperties);
  const { openApp, openSettings, closeWindow } = useAppActions();
  const { isPinned, togglePinned } = useTaskbarStore();

  const [selected, setSelected] = useState<ModuleKey | null>(null);
  const [menu, setMenu] = useState<MenuState | null>(null);
  const dragKey = useRef<ModuleKey | null>(null);

  const icons: ModuleKey[] = desktop.icons
    .filter((icon) => !icon.hidden)
    .map((icon) => icon.id)
    .filter((id): id is ModuleKey => (apps as string[]).includes(id));

  function iconMenu(key: ModuleKey, x: number, y: number) {
    const win = windows.find((w) => w.key === key);
    setMenu({
      x,
      y,
      items: [
        { type: "action", label: t("desktop.open"), onSelect: () => openApp(key) },
        {
          type: "action",
          label: isPinned(key) ? t("taskbar.unpin") : t("taskbar.pin"),
          onSelect: () => togglePinned(key),
        },
        {
          type: "action",
          label: t("desktop.openTab"),
          onSelect: () => {
            setOpenMode(key, "tab");
            window.open(`/app/${key}`, "_blank");
          },
        },
        ...(win
          ? [
              {
                type: "action" as const,
                label: t("desktop.closeWindow"),
                onSelect: () => closeWindow(key),
              },
            ]
          : []),
        { type: "separator" },
        {
          type: "action",
          label: t("taskbar.properties"),
          onSelect: () => openProperties(key),
        },
        {
          type: "action",
          label: t("desktop.hideIcon"),
          onSelect: () => setIconHidden(key, true),
        },
      ],
    });
  }

  function blankMenu(x: number, y: number) {
    setMenu({
      x,
      y,
      items: [
        {
          type: "action",
          label: t("desktop.newShortcut"),
          onSelect: () => openSettings("apps"),
        },
        {
          type: "action",
          label: t("desktop.changeWallpaper"),
          onSelect: () => openSettings("appearance"),
        },
        {
          type: "action",
          label: t("desktop.arrangeIcons"),
          onSelect: () => resetIconOrder(),
        },
        {
          type: "action",
          label: desktop.showIcons ? t("desktop.hideIcons") : t("desktop.showIcons"),
          onSelect: () => setShowIcons(!desktop.showIcons),
        },
        { type: "separator" },
        { type: "action", label: t("desktop.refresh"), onSelect: () => refetch() },
        {
          type: "action",
          label: t("desktop.resourceMonitor"),
          onSelect: () => openApp("monitor"),
        },
        { type: "action", label: t("nav.settings"), onSelect: () => openSettings("overview") },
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
    const order = [...icons];
    const from = order.indexOf(dragged);
    const to = order.indexOf(target);
    if (from < 0 || to < 0) return;
    order.splice(from, 1);
    order.splice(to, 0, dragged);
    setIconOrder(order);
  }

  return (
    <div className="flex h-full min-h-0">
      <div
        tabIndex={0}
        onKeyDown={onKeyDown}
        onClick={() => setSelected(null)}
        onContextMenu={(event) => {
          event.preventDefault();
          blankMenu(event.clientX, event.clientY);
        }}
        className={
          "grid h-full flex-1 content-start gap-x-5 gap-y-3 overflow-hidden p-6 outline-none " +
          "grid-flow-col auto-cols-[96px] grid-rows-[repeat(8,minmax(0,1fr))]"
        }
      >
        {desktop.showIcons &&
          icons.map((key) => {
            const isSelected = selected === key;
            return (
              <button
                key={key}
                type="button"
                draggable
                data-desktop-icon={key}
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
                  if (mobile) openApp(key);
                }}
                onDoubleClick={() => openApp(key)}
                onContextMenu={(event) => {
                  event.preventDefault();
                  event.stopPropagation();
                  setSelected(key);
                  iconMenu(key, event.clientX, event.clientY);
                }}
                data-selected={isSelected ? "true" : "false"}
                className={
                  "nui-interactive flex h-full max-h-24 w-24 flex-col items-center justify-center gap-1 rounded-2xl border p-1.5 outline-none focus-visible:ring-2 focus-visible:ring-white/70 " +
                  (isSelected
                    ? "border-white/25 bg-white/25 shadow-sm backdrop-blur-md"
                    : "border-transparent bg-transparent hover:border-white/20 hover:bg-white/15 hover:backdrop-blur-md")
                }
              >
                <AppIcon appId={key} label={t(`nav.${key}`)} size={44} strokeWidth={1.8} />
                <span className="line-clamp-2 w-full text-center text-[11px] font-medium leading-tight text-white [text-shadow:0_1px_2px_rgba(0,0,0,0.65)]">
                  {t(`nav.${key}`)}
                </span>
              </button>
            );
          })}
      </div>
      <Widgets />
      {menu && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          items={menu.items}
          onClose={() => setMenu(null)}
        />
      )}
    </div>
  );
}
