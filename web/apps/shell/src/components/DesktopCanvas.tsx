import {
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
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

/**
 * Desktop icon grid geometry (docs/design.md "图标网格").
 *
 * Cells keep ONE fixed size at every resolution — the row count is derived
 * from the measured workspace height, so icons never stretch or squash into
 * each other. Extra columns overflow horizontally (hidden scrollbar).
 */
const ICON_WIDTH = 96;
const ICON_HEIGHT = 96;
const ICON_GAP_X = 20;
const ICON_GAP_Y = 12;
const GRID_PADDING = 24;
/** Pointer travel before press turns into a drag instead of a click. */
const DRAG_THRESHOLD = 6;

interface MenuState {
  x: number;
  y: number;
  items: ContextMenuItem[];
}

interface IconDrag {
  key: ModuleKey;
  x: number;
  y: number;
  target: ModuleKey | null;
}

/**
 * Desktop canvas (docs/design.md "桌面画布与图标网格"): fixed wallpaper shows
 * through, icons flow top-to-bottom in columns of the row count the current
 * viewport can hold, each a rounded-2xl tile with a stable colour block;
 * right-click offers wallpaper/arrange/visibility actions.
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
  const [rows, setRows] = useState(8);
  const [drag, setDrag] = useState<IconDrag | null>(null);
  const gridRef = useRef<HTMLDivElement | null>(null);
  const suppressClick = useRef(false);

  const icons: ModuleKey[] = desktop.icons
    .filter((icon) => !icon.hidden)
    .map((icon) => icon.id)
    .filter((id): id is ModuleKey => (apps as string[]).includes(id));

  // Row count follows the real height of the workspace: fixed 96px cells,
  // as many rows as fit, and the rest flows into more columns.
  useLayoutEffect(() => {
    const el = gridRef.current;
    if (!el) return;
    const measure = () => {
      const available = el.clientHeight - GRID_PADDING * 2;
      const next = Math.max(
        1,
        Math.floor((available + ICON_GAP_Y) / (ICON_HEIGHT + ICON_GAP_Y)),
      );
      setRows(next);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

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

  function onKeyDown(event: KeyboardEvent) {
    if (icons.length === 0) return;
    const index = selected ? icons.indexOf(selected) : -1;
    switch (event.key) {
      case "ArrowRight": {
        event.preventDefault();
        const next = index < 0 ? 0 : Math.min(index + rows, icons.length - 1);
        setSelected(icons[next] ?? icons[0] ?? null);
        break;
      }
      case "ArrowLeft": {
        event.preventDefault();
        const next = index < 0 ? 0 : Math.max(index - rows, 0);
        setSelected(icons[next] ?? icons[0] ?? null);
        break;
      }
      case "ArrowDown":
        event.preventDefault();
        setSelected(icons[(index + 1) % icons.length] ?? icons[0] ?? null);
        break;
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

  /**
   * Pointer-driven icon drag. We deliberately do not use native HTML5 drag:
   * the hover tile has a backdrop blur, and the native drag image of such an
   * element is unreliable (it can capture far more than the icon). A small
   * floating ghost + elementFromPoint target reads as moving one icon on a
   * trackpad and never starts a page-level drag.
   */
  function startIconDrag(key: ModuleKey, event: ReactPointerEvent<HTMLButtonElement>) {
    if (event.button !== 0 || event.pointerType === "touch") return;
    const startX = event.clientX;
    const startY = event.clientY;
    const pointerId = event.pointerId;
    let active = false;

    function targetUnder(x: number, y: number): ModuleKey | null {
      const el = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-desktop-icon]");
      const hit = el?.dataset.desktopIcon as ModuleKey | undefined;
      return hit && hit !== key ? hit : null;
    }

    function cleanup() {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
    }

    function onMove(move: PointerEvent) {
      if (move.pointerId !== pointerId) return;
      if (!active) {
        const distance = Math.hypot(move.clientX - startX, move.clientY - startY);
        if (distance < DRAG_THRESHOLD) return;
        active = true;
        setSelected(key);
      }
      setDrag({
        key,
        x: move.clientX,
        y: move.clientY,
        target: targetUnder(move.clientX, move.clientY),
      });
    }

    function onUp(up: PointerEvent) {
      if (up.pointerId !== pointerId) return;
      cleanup();
      if (!active) return;
      // The click that follows this pointerup belongs to the drag, not a select.
      suppressClick.current = true;
      window.setTimeout(() => {
        suppressClick.current = false;
      }, 0);
      const target = targetUnder(up.clientX, up.clientY);
      if (target) reorder(key, target);
      setDrag(null);
    }

    function onCancel(cancel: PointerEvent) {
      if (cancel.pointerId !== pointerId) return;
      cleanup();
      setDrag(null);
    }

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
  }

  const gridStyle: CSSProperties = {
    gridTemplateRows: `repeat(${rows}, ${ICON_HEIGHT}px)`,
    gridAutoColumns: `${ICON_WIDTH}px`,
    columnGap: ICON_GAP_X,
    rowGap: ICON_GAP_Y,
  };

  return (
    <div className="flex h-full min-h-0">
      <div
        ref={gridRef}
        data-desktop-grid="true"
        tabIndex={0}
        onKeyDown={onKeyDown}
        onClick={() => setSelected(null)}
        onContextMenu={(event) => {
          event.preventDefault();
          blankMenu(event.clientX, event.clientY);
        }}
        style={gridStyle}
        className={
          "nui-desktop-grid grid h-full min-h-0 flex-1 content-start grid-flow-col " +
          "overflow-x-auto overflow-y-hidden p-6 outline-none select-none"
        }
      >
        {desktop.showIcons &&
          icons.map((key) => {
            const isSelected = selected === key;
            const isDropTarget = drag?.target === key;
            const isDragging = drag?.key === key;
            return (
              <button
                key={key}
                type="button"
                data-desktop-icon={key}
                data-drop-target={isDropTarget ? "true" : undefined}
                onPointerDown={(event) => startIconDrag(key, event)}
                onDragStart={(event) => event.preventDefault()}
                onClick={(event) => {
                  event.stopPropagation();
                  if (suppressClick.current) return;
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
                  "nui-interactive flex h-24 w-24 flex-col items-center justify-center gap-1 rounded-2xl border p-1.5 outline-none focus-visible:ring-2 focus-visible:ring-white/70 " +
                  (isDragging ? "opacity-40 " : "") +
                  (isSelected || isDropTarget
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
      {drag ? (
        <div
          aria-hidden="true"
          style={{ left: drag.x, top: drag.y }}
          className="pointer-events-none fixed z-50 flex w-24 -translate-x-1/2 -translate-y-1/2 flex-col items-center justify-center gap-1 rounded-2xl border border-white/25 bg-white/20 p-1.5 shadow-lg"
        >
          <AppIcon appId={drag.key} label={t(`nav.${drag.key}`)} size={44} strokeWidth={1.8} />
          <span className="line-clamp-2 w-full text-center text-[11px] font-medium leading-tight text-white [text-shadow:0_1px_2px_rgba(0,0,0,0.65)]">
            {t(`nav.${drag.key}`)}
          </span>
        </div>
      ) : null}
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
