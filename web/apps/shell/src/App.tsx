import { useEffect, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { BrowserRouter, Navigate, Outlet, Route, Routes, useParams } from "react-router-dom";
import { ApiError, useApiClient, type SystemInfo } from "@nastra/api";
import { StateTranslatorProvider, Toaster } from "@nastra/ui";
import { LAYOUT_RESET_EVENT } from "@nastra/settings/store";
import { AppPropertiesDialog } from "./components/AppPropertiesDialog";
import { DesktopCanvas } from "./components/DesktopCanvas";
import { DesktopWallpaper } from "./components/DesktopWallpaper";
import { Launcher } from "./components/Launcher";
import { LoginPage } from "./components/LoginPage";
import { isModuleKey } from "./components/modulePages";
import { NotificationBell } from "./components/NotificationBell";
import { MobileTabBar, Taskbar } from "./components/Taskbar";
import { UserMenu } from "./components/UserMenu";
import { WindowManager } from "./components/WindowManager";
import { useAppActions } from "./hooks/useAppActions";
import { useBreakpoint } from "./hooks/useBreakpoint";
import { useHotkeys } from "./hooks/useHotkeys";
import { useApplyTheme, useWallpaperMirror } from "./hooks/useTheme";
import { useWelcomeStore } from "./stores/useWelcomeStore";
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

/**
 * Shell layout (docs/design.md v0.6): three core components only — the
 * fixed left vertical taskbar, the desktop canvas (wallpaper + icon grid +
 * floating windows) filling the rest, and the centered Launcher overlay.
 * No top bar: the launcher lives on the taskbar top and ⌘K works globally.
 */
function ShellLayout() {
  const breakpoint = useBreakpoint();
  const mobile = breakpoint === "mobile";
  const { propertiesApp } = useTopBarStore();
  const { openApp } = useAppActions();
  const welcomeAutoOpen = useWelcomeStore((state) => state.autoOpen);
  const welcomeOpened = useRef(false);
  useWallpaperMirror();
  useHotkeys();

  useEffect(() => {
    const resetLayout = () => useShellStore.getState().resetLayout();
    window.addEventListener(LAYOUT_RESET_EVENT, resetLayout);
    return () => window.removeEventListener(LAYOUT_RESET_EVENT, resetLayout);
  }, []);

  // Welcome Center is the first window the desktop opens by itself (docs/design.md
  // "欢迎中心"), once per desktop load. A deep link to another app is left
  // alone: only the landing route and the default monitor route pop it up.
  useEffect(() => {
    if (!welcomeAutoOpen || welcomeOpened.current) return;
    welcomeOpened.current = true;
    const path = window.location.pathname;
    if (path.startsWith("/app/") && !/^\/app\/monitor(\/|$)/.test(path)) return;
    openApp("welcome");
  }, [welcomeAutoOpen, openApp]);

  // The taskbar is a fixed-width rail at every desktop viewport size
  // (--nastra-taskbar-width); the workspace always clears exactly that width.
  const workspaceStyle = mobile
    ? undefined
    : { paddingLeft: "var(--nastra-taskbar-width)" };

  return (
    <div className="relative h-[100dvh] w-full overflow-hidden">
      <DesktopWallpaper />
      {!mobile && <Taskbar />}
      <div className="relative z-10 flex h-[100dvh] flex-col" style={workspaceStyle}>
        <main className="relative min-h-0 min-w-0 flex-1 overflow-hidden">
          <DesktopCanvas />
          <WindowManager />
          <Outlet />
        </main>
        {mobile && <MobileTabBar />}
      </div>
      {/* Mobile has no taskbar column: keep notifications + user reachable in
          a small floating pill at the top-right corner. */}
      {mobile && (
        <div
          className="nui-glass fixed right-2 z-30 flex items-center gap-1 rounded-full border border-nui-glass-border p-1"
          style={{ top: "calc(env(safe-area-inset-top) + 8px)" }}
        >
          <NotificationBell />
          <UserMenu />
        </div>
      )}
      <Launcher />
      {propertiesApp && <AppPropertiesDialog appId={propertiesApp} />}
      <Toaster />
    </div>
  );
}

/**
 * Auth guard for every /app route: without a live session the shell must not
 * render (it would show raw UNAUTHORIZED errors inside the desktop). A 401
 * from the session check sends the browser back to /login instead.
 */
function RequireAuth() {
  const api = useApiClient();
  const systemQuery = useQuery({
    queryKey: ["system"],
    queryFn: ({ signal }) => api.get<SystemInfo>("/api/v1/system", undefined, signal),
    retry: false,
  });

  if (systemQuery.isPending) {
    return <div className="h-[100dvh]" aria-busy="true" />;
  }
  const error = systemQuery.error as ApiError | null;
  if (error && error.code === "UNAUTHORIZED") {
    return <Navigate to="/login" replace />;
  }
  return <Outlet />;
}

export default function App() {
  useApplyTheme();
  const { t } = useTranslation();

  return (
    <StateTranslatorProvider translate={t}>
      <BrowserRouter>
        <Routes>
          <Route path="/login" element={<LoginPage />} />
          <Route element={<RequireAuth />}>
            <Route element={<ShellLayout />}>
              <Route path="/" element={<Navigate to="/app/monitor" replace />} />
              <Route path="/app/quickstart" element={<Navigate to="/app/welcome" replace />} />
              <Route path="/app/:module/:section?" element={<RouteBridge />} />
              <Route path="*" element={<Navigate to="/app/monitor" replace />} />
            </Route>
          </Route>
        </Routes>
      </BrowserRouter>
    </StateTranslatorProvider>
  );
}
