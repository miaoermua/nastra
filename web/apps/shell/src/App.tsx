import { useEffect } from "react";
import { BrowserRouter, Navigate, Outlet, Route, Routes, useParams } from "react-router-dom";
import { AppPropertiesDialog } from "./components/AppPropertiesDialog";
import { DesktopCanvas } from "./components/DesktopCanvas";
import { DesktopWallpaper } from "./components/DesktopWallpaper";
import { Launcher } from "./components/Launcher";
import { LoginPage } from "./components/LoginPage";
import { isModuleKey } from "./components/modulePages";
import { ResourceMonitor } from "./components/ResourceMonitor";
import { MobileTabBar, Taskbar } from "./components/Taskbar";
import { TopBar } from "./components/TopBar";
import { WindowManager } from "./components/WindowManager";
import { useAppActions } from "./hooks/useAppActions";
import { useBreakpoint } from "./hooks/useBreakpoint";
import { useHotkeys } from "./hooks/useHotkeys";
import { useApplyTheme, useWallpaperMirror } from "./hooks/useTheme";
import { useShellStore } from "./stores/useShellStore";
import { useTopBarStore } from "./stores/useTopBarStore";

/**
 * Keeps the URL and the floating window manager in step: /app/<module>
 * focuses (or opens) that module's window, and the settings section is
 * remembered on the settings window (docs/design.md "地址与路由").
 */
function RouteBridge() {
  const params = useParams<{ module?: string; section?: string }>();
  const { openApp, activateWindow } = useAppActions();
  const moduleParam = params.module;
  const section = params.section;

  useEffect(() => {
    if (!isModuleKey(moduleParam)) return;
    const key = moduleParam;
    const state = useShellStore.getState();
    const existing = state.windows.find((w) => w.key === key);
    if (!existing) {
      openApp(key, { section });
      return;
    }
    if (key === "settings" && section && existing.section !== section) {
      state.updateWindowSection(key, section);
    }
    if (existing.minimized) activateWindow(key);
    else state.focusWindow(key);
    // openApp / activateWindow are stable callbacks; we only re-run when the
    // route's module or settings section changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [moduleParam, section]);

  return null;
}

/** Desktop chrome shared by every /app route (docs/design.md v0.5 layout). */
function ShellLayout() {
  const breakpoint = useBreakpoint();
  const resourceMonitorOpen = useShellStore((state) => state.resourceMonitorOpen);
  const { propertiesApp } = useTopBarStore();
  useWallpaperMirror();
  useHotkeys();

  return (
    <div className="relative flex h-[100dvh] w-full flex-col overflow-hidden">
      <DesktopWallpaper />
      <TopBar />
      <div className="relative z-10 flex min-h-0 flex-1">
        {breakpoint !== "mobile" && <Taskbar />}
        <main className="relative min-w-0 flex-1 overflow-hidden">
          <DesktopCanvas />
          <WindowManager />
          <Outlet />
        </main>
      </div>
      {breakpoint === "mobile" && <MobileTabBar />}
      <Launcher />
      {resourceMonitorOpen && <ResourceMonitor />}
      {propertiesApp && <AppPropertiesDialog appId={propertiesApp} />}
    </div>
  );
}

export default function App() {
  useApplyTheme();

  return (
    <BrowserRouter>
      <Routes>
        <Route path="/login" element={<LoginPage />} />
        <Route element={<ShellLayout />}>
          <Route path="/" element={<Navigate to="/app/dashboard" replace />} />
          <Route path="/app/:module/:section?" element={<RouteBridge />} />
          <Route path="*" element={<Navigate to="/app/dashboard" replace />} />
        </Route>
      </Routes>
    </BrowserRouter>
  );
}
