import { useCallback } from "react";
import { useNavigate } from "react-router-dom";
import { useLauncherStore } from "../stores/useLauncherStore";
import { useShellStore } from "../stores/useShellStore";
import type { ModuleKey, OpenMode, WindowState } from "../stores/persist";

/** URL for a window: `/app/<module>`, with the settings section preserved. */
export function pathForWindow(key: ModuleKey, win?: WindowState): string {
  if (key === "settings") return `/app/settings/${win?.section ?? "overview"}`;
  return `/app/${key}`;
}

function navigateIfNeeded(navigate: (path: string) => void, path: string): void {
  if (typeof window !== "undefined" && window.location.pathname === path) return;
  navigate(path);
}

/**
 * Window lifecycle + URL sync in one place: opening, focusing, minimizing and
 * closing keep the URL (the single source of truth for the focused module)
 * in step with the floating window manager.
 */
export function useAppActions(): {
  openApp: (key: ModuleKey, opts?: { section?: string }) => void;
  openSettings: (section: string) => void;
  activateWindow: (key: ModuleKey) => void;
  focusWindowAt: (key: ModuleKey) => void;
  minimizeWindow: (key: ModuleKey) => void;
  restoreWindow: (key: ModuleKey) => void;
  closeWindow: (key: ModuleKey) => void;
} {
  const navigate = useNavigate();

  const openApp = useCallback(
    (key: ModuleKey, opts?: { section?: string }) => {
      const state = useShellStore.getState();
      const mode: OpenMode = state.openModes[key] ?? "window";
      if (mode === "tab") {
        window.open(`/app/${key}`, "_blank");
        return;
      }
      state.openWindow(key, opts);
      const win = useShellStore.getState().windows.find((w) => w.key === key);
      navigateIfNeeded(navigate, pathForWindow(key, win));
    },
    [navigate],
  );

  const openSettings = useCallback(
    (section: string) => {
      useShellStore.getState().openWindow("settings", { section });
      useLauncherStore.getState().closeLauncher();
      navigateIfNeeded(navigate, `/app/settings/${section}`);
    },
    [navigate],
  );

  const activateWindow = useCallback(
    (key: ModuleKey) => {
      const state = useShellStore.getState();
      const win = state.windows.find((w) => w.key === key);
      if (!win) {
        openApp(key);
        return;
      }
      if (win.minimized) state.restoreWindow(key);
      else state.focusWindow(key);
      navigateIfNeeded(navigate, pathForWindow(key, win));
    },
    [navigate, openApp],
  );

  const focusWindowAt = useCallback(
    (key: ModuleKey) => {
      const state = useShellStore.getState();
      const win = state.windows.find((w) => w.key === key);
      if (!win) return;
      state.focusWindow(key);
      navigateIfNeeded(navigate, pathForWindow(key, win));
    },
    [navigate],
  );

  const minimizeWindow = useCallback(
    (key: ModuleKey) => {
      useShellStore.getState().minimizeWindow(key);
      const next = useShellStore.getState().activeKey;
      if (next) {
        const win = useShellStore.getState().windows.find((w) => w.key === next);
        navigateIfNeeded(navigate, pathForWindow(next, win));
      }
    },
    [navigate],
  );

  const restoreWindow = useCallback(
    (key: ModuleKey) => {
      useShellStore.getState().restoreWindow(key);
      const win = useShellStore.getState().windows.find((w) => w.key === key);
      navigateIfNeeded(navigate, pathForWindow(key, win));
    },
    [navigate],
  );

  const closeWindow = useCallback(
    (key: ModuleKey) => {
      useShellStore.getState().closeWindow(key);
      const next = useShellStore.getState().activeKey;
      if (next) {
        const win = useShellStore.getState().windows.find((w) => w.key === next);
        navigateIfNeeded(navigate, pathForWindow(next, win));
      }
      // Last window closed: the URL stays put and the desktop shows through.
    },
    [navigate],
  );

  return {
    openApp,
    openSettings,
    activateWindow,
    focusWindowAt,
    minimizeWindow,
    restoreWindow,
    closeWindow,
  };
}
