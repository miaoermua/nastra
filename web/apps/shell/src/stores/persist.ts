import type { WallpaperConfig } from "@nastra/settings/store";

/**
 * Shell persistence schema, v2 (docs/design.md "持久化"). Stored in
 * localStorage under `nastra.windows`; the wallpaper slots themselves still
 * live in `settings.desktop.wallpaper` (nastra.settings) and `desktop.wallpaper`
 * / `ui.wallpaper` here mirror the active config for completeness.
 */
export const SHELL_STORAGE_KEY = "nastra.windows";
export const PERSIST_VERSION = 2;

export type ModuleKey = "dashboard" | "services" | "logs" | "files" | "settings";

/** Built-in shell apps, in desktop order. */
export const MODULE_KEYS: ModuleKey[] = [
  "dashboard",
  "services",
  "logs",
  "files",
  "settings",
];

/** How an app opens: embedded in a shell window, or a new browser tab. */
export type OpenMode = "window" | "tab";

export type WidgetId = "system" | "modules";

export type ThemePreference = "light" | "dark" | "system";

/** Launcher / properties categories (docs/design.md "Launcher"). */
export type AppCategory = "system" | "storage" | "tools";

export const APP_CATEGORIES: Record<ModuleKey, AppCategory> = {
  dashboard: "system",
  services: "system",
  logs: "system",
  files: "storage",
  settings: "tools",
};

/** One desktop icon entry; array order is the desktop order. */
export interface IconState {
  id: string;
  hidden: boolean;
}

/** A floating window in workspace coordinates (below the top bar, right of the taskbar). */
export interface WindowState {
  key: ModuleKey;
  x: number;
  y: number;
  width: number;
  height: number;
  minimized: boolean;
  maximized: boolean;
  /** Stacking order; higher is on top. */
  z: number;
  /** Last settings section shown in this window. */
  section?: string;
}

export interface PersistedState {
  version: 2;
  desktop: {
    icons: IconState[];
    wallpaper: WallpaperConfig;
    showIcons: boolean;
  };
  taskbar: {
    pinned: string[];
    order: string[];
    position: "left" | "bottom";
  };
  topbar: {
    layout: "macos-drawer";
  };
  windows: WindowState[];
  ui: {
    theme: ThemePreference;
    wallpaper: WallpaperConfig;
  };
}

const DEFAULT_WALLPAPER_CONFIG: WallpaperConfig = {
  type: "bing",
  resolution: "1920x1080",
};

/** Default pinned taskbar apps: 文件、概览、服务、日志、设置 (docs/design.md). */
export const DEFAULT_PINNED: string[] = [
  "files",
  "dashboard",
  "services",
  "logs",
  "settings",
];

export const DEFAULT_ICONS: IconState[] = MODULE_KEYS.map((id) => ({
  id,
  hidden: false,
}));

export const DEFAULT_PERSISTED: PersistedState = {
  version: PERSIST_VERSION,
  desktop: {
    icons: DEFAULT_ICONS,
    wallpaper: DEFAULT_WALLPAPER_CONFIG,
    showIcons: true,
  },
  taskbar: {
    pinned: DEFAULT_PINNED,
    order: DEFAULT_PINNED,
    position: "left",
  },
  topbar: { layout: "macos-drawer" },
  windows: [],
  ui: { theme: "system", wallpaper: DEFAULT_WALLPAPER_CONFIG },
};

/* ── Window geometry ──────────────────────────────────────────────────── */

export const TOPBAR_HEIGHT = 34;
export const MOBILE_TABBAR_HEIGHT = 56;
export const TASKBAR_WIDTH_FULL = 280;
export const TASKBAR_WIDTH_COMPACT = 64;
export const WINDOW_MIN_WIDTH = 320;
export const WINDOW_MIN_HEIGHT = 220;

/** Usable workspace size for the current viewport and breakpoint. */
export function workspaceSize(): { width: number; height: number } {
  if (typeof window === "undefined") return { width: 1200, height: 760 };
  const width = window.innerWidth;
  const mobile = width < 768;
  const compact = width < 1024;
  const taskbar =
    mobile ? 0 : compact ? TASKBAR_WIDTH_COMPACT : TASKBAR_WIDTH_FULL;
  const bottom = mobile ? MOBILE_TABBAR_HEIGHT : 0;
  return {
    width: Math.max(WINDOW_MIN_WIDTH, width - taskbar),
    height: Math.max(
      WINDOW_MIN_HEIGHT,
      window.innerHeight - TOPBAR_HEIGHT - bottom,
    ),
  };
}

/** Cascade position and size for a newly opened window. */
export function cascadeBounds(index: number): {
  x: number;
  y: number;
  width: number;
  height: number;
} {
  const ws = workspaceSize();
  const width = Math.min(880, Math.max(WINDOW_MIN_WIDTH, ws.width - 96));
  const height = Math.min(600, Math.max(WINDOW_MIN_HEIGHT, ws.height - 96));
  const step = (index % 6) * 32;
  return { x: 48 + step, y: 36 + step, width, height };
}
