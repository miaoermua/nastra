import {
  Suspense,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { useParams } from "react-router-dom";
import { Maximize2, Minimize2, Minus, X } from "lucide-react";
import { useAppActions } from "../hooks/useAppActions";
import { useBreakpoint } from "../hooks/useBreakpoint";
import { useShellStore } from "../stores/useShellStore";
import {
  WINDOW_MIN_HEIGHT,
  WINDOW_MIN_WIDTH,
  workspaceSize,
  type ModuleKey,
  type WindowState,
} from "../stores/persist";
import { AppIcon } from "./AppIcon";
import { isModuleKey, ModuleErrorBoundary, ModuleFallback, modulePage } from "./modulePages";

type ResizeDir = "n" | "s" | "e" | "w" | "ne" | "nw" | "se" | "sw";

const RESIZE_HANDLES: Array<{ dir: ResizeDir; className: string }> = [
  { dir: "n", className: "left-3 right-3 top-0 h-1.5 cursor-ns-resize" },
  { dir: "s", className: "bottom-0 left-3 right-3 h-1.5 cursor-ns-resize" },
  { dir: "e", className: "right-0 top-3 bottom-3 w-1.5 cursor-ew-resize" },
  { dir: "w", className: "left-0 top-3 bottom-3 w-1.5 cursor-ew-resize" },
  { dir: "nw", className: "left-0 top-0 h-3 w-3 cursor-nwse-resize" },
  { dir: "ne", className: "right-0 top-0 h-3 w-3 cursor-nesw-resize" },
  { dir: "sw", className: "left-0 bottom-0 h-3 w-3 cursor-nesw-resize" },
  { dir: "se", className: "right-0 bottom-0 h-3 w-3 cursor-nwse-resize" },
];

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

function WindowFrame({
  win,
  focused,
  mobile,
  section,
}: {
  win: WindowState;
  focused: boolean;
  mobile: boolean;
  section?: string;
}) {
  const { t } = useTranslation();
  const { focusWindowAt, minimizeWindow, closeWindow } = useAppActions();
  const title = t(`nav.${win.key}`);
  const hidden = mobile && (!focused || win.minimized);

  function startDrag(event: ReactPointerEvent<HTMLDivElement>) {
    if (mobile || win.maximized || event.button !== 0) return;
    if ((event.target as HTMLElement).closest("button")) return;
    event.preventDefault();
    focusWindowAt(win.key);
    const startX = event.clientX;
    const startY = event.clientY;
    const originX = win.x;
    const originY = win.y;
    const width = win.width;
    const onMove = (move: PointerEvent) => {
      const ws = workspaceSize();
      // Keep at least 40px of the title bar inside the workspace.
      const x = clamp(originX + move.clientX - startX, 40 - width, ws.width - 40);
      const y = clamp(originY + move.clientY - startY, 0, ws.height - 40);
      useShellStore.getState().moveWindow(win.key, x, y);
    };
    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  }

  function startResize(dir: ResizeDir, event: ReactPointerEvent<HTMLDivElement>) {
    if (mobile || win.maximized) return;
    event.preventDefault();
    event.stopPropagation();
    const start = {
      pointerX: event.clientX,
      pointerY: event.clientY,
      x: win.x,
      y: win.y,
      width: win.width,
      height: win.height,
    };
    const onMove = (move: PointerEvent) => {
      const dx = move.clientX - start.pointerX;
      const dy = move.clientY - start.pointerY;
      let { x, y, width, height } = start;
      if (dir.includes("e")) width = start.width + dx;
      if (dir.includes("s")) height = start.height + dy;
      if (dir.includes("w")) {
        width = start.width - dx;
        x = start.x + dx;
      }
      if (dir.includes("n")) {
        height = start.height - dy;
        y = start.y + dy;
      }
      if (width < WINDOW_MIN_WIDTH) {
        if (dir.includes("w")) x = start.x + start.width - WINDOW_MIN_WIDTH;
        width = WINDOW_MIN_WIDTH;
      }
      if (height < WINDOW_MIN_HEIGHT) {
        if (dir.includes("n")) y = start.y + start.height - WINDOW_MIN_HEIGHT;
        height = WINDOW_MIN_HEIGHT;
      }
      useShellStore.getState().resizeWindow(win.key, { x, y, width, height });
    };
    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  }

  let style: CSSProperties;
  if (mobile) {
    style = { position: "absolute", inset: 0, zIndex: win.z, display: hidden ? "none" : "flex" };
  } else if (win.maximized) {
    style = { position: "absolute", left: 0, top: 0, width: "100%", height: "100%", zIndex: win.z };
  } else {
    style = {
      position: "absolute",
      left: win.x,
      top: win.y,
      width: win.width,
      height: win.height,
      zIndex: win.z,
    };
  }

  return (
    <div
      role="dialog"
      aria-label={title}
      data-window={win.key}
      data-maximized={win.maximized ? "true" : "false"}
      data-minimized={win.minimized ? "true" : "false"}
      style={style}
      onPointerDownCapture={() => {
        if (!focused) focusWindowAt(win.key);
      }}
      className={
        "pointer-events-auto flex origin-center flex-col overflow-hidden border border-black/[0.06] bg-white transition-[transform,opacity,box-shadow] duration-[180ms] ease-[cubic-bezier(0.2,0,0,1)] dark:border-white/[0.08] dark:bg-zinc-950 " +
        (win.maximized || mobile ? "rounded-none " : "rounded-xl ") +
        (focused
          ? "shadow-[0_8px_32px_rgba(0,0,0,0.18)] "
          : "shadow-[0_2px_8px_rgba(0,0,0,0.08)] ") +
        (!mobile && win.minimized
          ? "pointer-events-none scale-[0.92] opacity-30 "
          : "scale-100 opacity-100 ")
      }
    >
      <div
        onPointerDown={startDrag}
        onDoubleClick={(event) => {
          if (mobile || (event.target as HTMLElement).closest("button")) return;
          useShellStore.getState().toggleMaximize(win.key);
        }}
        className="relative z-10 flex h-9 shrink-0 select-none items-center gap-2 border-b border-black/[0.06] bg-white/70 px-3 backdrop-blur-[16px] dark:border-white/[0.08] dark:bg-zinc-900/70"
      >
        <AppIcon appId={win.key} label={title} size={18} tile={false} className="text-zinc-600 dark:text-zinc-300" />
        <span className="flex-1 truncate text-xs font-medium">{title}</span>
        {!mobile && (
          <button
            type="button"
            aria-label={win.maximized ? t("window.restore") : t("window.maximize")}
            onClick={() => useShellStore.getState().toggleMaximize(win.key)}
            className="relative z-30 rounded p-1 text-zinc-400 hover:bg-black/[0.06] hover:text-zinc-700 dark:hover:bg-white/10 dark:hover:text-zinc-200"
          >
            {win.maximized ? (
              <Minimize2 size={13} strokeWidth={2} />
            ) : (
              <Maximize2 size={13} strokeWidth={2} />
            )}
          </button>
        )}
        <button
          type="button"
          aria-label={t("taskbar.minimize")}
          onClick={() => minimizeWindow(win.key)}
          className="relative z-30 rounded p-1 text-zinc-400 hover:bg-black/[0.06] hover:text-zinc-700 dark:hover:bg-white/10 dark:hover:text-zinc-200"
        >
          <Minus size={13} strokeWidth={2} />
        </button>
        <button
          type="button"
          aria-label={t("taskbar.close")}
          onClick={() => closeWindow(win.key)}
          className="relative z-30 rounded p-1 text-zinc-400 hover:bg-red-50 hover:text-red-600 dark:hover:bg-red-950/50 dark:hover:text-red-400"
        >
          <X size={13} strokeWidth={2} />
        </button>
      </div>

      <div className="relative z-10 min-h-0 min-w-0 flex-1 overflow-auto bg-white p-3 dark:bg-zinc-950">
        <ModuleErrorBoundary>
          <Suspense fallback={<ModuleFallback />}>
            {modulePage(win.key, win.key === "settings" ? section : undefined)}
          </Suspense>
        </ModuleErrorBoundary>
      </div>

      {!mobile &&
        !win.maximized &&
        RESIZE_HANDLES.map(({ dir, className }) => (
          <div
            key={dir}
            data-resize={dir}
            aria-hidden="true"
            onPointerDown={(event) => startResize(dir, event)}
            className={"absolute z-20 " + className}
          />
        ))}
    </div>
  );
}

/**
 * Floating window layer (docs/design.md "窗口管理器"): native desktop-style
 * windows inside the workspace — below the top bar and right of the taskbar.
 * Windows are persisted in `nastra.windows` v2; the focused window's module
 * is mirrored in the URL by RouteBridge.
 */
export function WindowManager() {
  const breakpoint = useBreakpoint();
  const mobile = breakpoint === "mobile";
  const windows = useShellStore((state) => state.windows);
  const activeKey = useShellStore((state) => state.activeKey);
  const params = useParams<{ module?: string; section?: string }>();
  const routeKey: ModuleKey | undefined = isModuleKey(params.module)
    ? params.module
    : undefined;

  return (
    <div className="pointer-events-none absolute inset-0 z-10">
      {windows.map((win) => {
        let section: string | undefined;
        if (win.key === "settings") {
          section =
            win.key === routeKey ? params.section : (win.section ?? "overview");
        }
        return (
          <WindowFrame
            key={win.key}
            win={win}
            focused={activeKey === win.key}
            mobile={mobile}
            section={section}
          />
        );
      })}
    </div>
  );
}
