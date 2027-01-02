import {
  Suspense,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { useParams } from "react-router-dom";
import { AppWindow, WindowControls, cn, type WindowMode } from "@nastra/ui";
import { LogsNav } from "@nastra/logs/nav";
import { SettingsNav } from "@nastra/settings/nav";
import { useSettingsStore } from "@nastra/settings/store";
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
import { WelcomeNav } from "./Welcome";
import { MonitorNav } from "./ResourceMonitor";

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
  mode,
}: {
  win: WindowState;
  focused: boolean;
  mobile: boolean;
  section?: string;
  mode: WindowMode;
}) {
  const { t } = useTranslation();
  const { focusWindowAt, minimizeWindow, closeWindow } = useAppActions();
  const title = t(`nav.${win.key}`);
  const hidden = mobile && (!focused || win.minimized);
  const isSettings = win.key === "settings";
  const nav =
    win.key === "settings" ? (
      <SettingsNav section={section} />
    ) : win.key === "logs" ? (
      <LogsNav />
    ) : win.key === "monitor" ? (
      <MonitorNav />
    ) : win.key === "welcome" ? (
      <WelcomeNav />
    ) : undefined;
  const navLabel =
    win.key === "settings"
      ? t("nav.settings")
      : win.key === "logs"
        ? t("nav.logs")
        : win.key === "monitor"
          ? t("nav.monitor")
          : win.key === "welcome"
            ? t("nav.welcome")
            : undefined;

  function startDrag(event: ReactPointerEvent<HTMLElement>) {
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
  if (mobile && win.maximized) {
    style = {
      position: "absolute",
      inset: "calc(env(safe-area-inset-top) + 48px) 0 0",
      zIndex: win.z,
      display: hidden ? "none" : "flex",
    };
  } else if (mobile) {
    style = {
      position: "absolute",
      top: "calc(env(safe-area-inset-top) + 56px)",
      right: 0,
      bottom: 12,
      left: 0,
      width: "min(calc(100% - 24px), 520px)",
      height: "min(calc(100% - 112px), 680px)",
      margin: "auto",
      zIndex: win.z,
      display: hidden ? "none" : "flex",
    };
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
      className={cn("pointer-events-auto", !mobile && win.minimized && "pointer-events-none")}
    >
      <AppWindow
        title={title}
        icon={<AppIcon appId={win.key} label={title} size={16} tile={false} />}
        mode={mode}
        focused={focused}
        minimized={!mobile && win.minimized}
        flush={win.maximized}
        controls={
          <WindowControls
            variant={mobile ? "classic" : mode}
            labels={{
              close: t("taskbar.close"),
              minimize: t("taskbar.minimize"),
              maximize: t("window.maximize"),
              restore: t("window.restore"),
            }}
            maximized={win.maximized}
            showMaximize
            onClose={() => closeWindow(win.key)}
            onMinimize={() => minimizeWindow(win.key)}
            onToggleMaximize={() => useShellStore.getState().toggleMaximize(win.key)}
          />
        }
        nav={nav}
        navLabel={navLabel}
        navCollapseLabels={{
          collapse: t("window.collapseSidebar"),
          expand: t("window.expandSidebar"),
        }}
        titleBarProps={{
          onPointerDown: startDrag,
          onDoubleClick: (event) => {
            if (mobile || (event.target as HTMLElement).closest("button")) return;
            useShellStore.getState().toggleMaximize(win.key);
          },
        }}
        className="h-full w-full"
      >
        <ModuleErrorBoundary>
          <Suspense fallback={<ModuleFallback />}>
            {modulePage(win.key, isSettings ? section : undefined)}
          </Suspense>
        </ModuleErrorBoundary>
      </AppWindow>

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
 * Floating window layer (docs/design.md "窗口管理器"): desktop-style windows
 * inside the workspace, right of the fixed taskbar rail. Windows are
 * persisted in `nastra.windows` v2; the focused window's module is mirrored
 * in the URL by RouteBridge. Both titlebar modes (classic / modern) come
 * from the same `@nastra/ui` window chrome.
 */
export function WindowManager() {
  const breakpoint = useBreakpoint();
  const mobile = breakpoint === "mobile";
  const windows = useShellStore((state) => state.windows);
  const activeKey = useShellStore((state) => state.activeKey);
  const windowMode = useSettingsStore((state) => state.appearance.windowMode);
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
            mode={windowMode}
          />
        );
      })}
    </div>
  );
}
