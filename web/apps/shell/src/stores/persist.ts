import type { WallpaperConfig } from "@nastra/settings/store";

/**
 * Shell persistence schema, v2 (docs/design.md "持久化"). Stored in
 * localStorage under `nastra.windows`; the wallpaper slots themselves still
 * live in `settings.appearance.wallpaper` (nastra.settings) and `desktop.wallpaper`
 * / `ui.wallpaper` here mirror the active config for completeness. `ui.theme` is
 * retained only for migration from older shell versions.
 */
export const SHELL_STORAGE_KEY = "nastra.windows";
export const PERSIST_VERSION = 2;

export type ModuleKey =
  | "welcome"
  | "monitor"
  | "services"
  | "logs"
  | "files"
  | "settings";

/**
 * Built-in shell apps, in desktop order. Welcome Center is the first entry and
 * opens by itself when the desktop loads; the resource monitor is a
 * standalone app and the old "dashboard" (概览) entry is gone (settings still
 * has its own overview section).
 */
export const MODULE_KEYS: ModuleKey[] = [
  "welcome",
  "monitor",
  "services",
  "logs",
  "files",
  "settings",
];

/** How an app opens: embedded in a shell window, or a new browser tab. */
export type OpenMode = "window" | "tab";

export type ThemePreference = "light" | "dark" | "system";

export type WidgetId = "status" | "network" | "disk_io" | "space" | "system" | "modules";

/** Default widget order (also the order the settings page lists them). */
export const DEFAULT_WIDGET_ORDER: WidgetId[] = [
  "status",
  "network",
  "disk_io",
  "space",
  "system",
  "modules",
];

/** Launcher / properties categories (docs/design.md "Launcher"). */
export type AppCategory = "system" | "storage" | "tools";

export const APP_CATEGORIES: Record<ModuleKey, AppCategory> = {
  welcome: "tools",
  monitor: "system",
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

/** Default pinned taskbar apps: 文件、资源监视器、服务、日志、设置 (docs/design.md). */
export const DEFAULT_PINNED: string[] = [
  "files",
  "monitor",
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
  windows: [],
  ui: { theme: "system", wallpaper: DEFAULT_WALLPAPER_CONFIG },
};

/* ── Window geometry ──────────────────────────────────────────────────── */

export const MOBILE_TABBAR_HEIGHT = 56;
/**
 * Left taskbar width. One fixed value for every desktop viewport — wide
 * screens keep the same narrow rail (tokens.css `--nastra-taskbar-width`).
 */
export const TASKBAR_WIDTH = 72;
export const WINDOW_MIN_WIDTH = 320;
export const WINDOW_MIN_HEIGHT = 220;

/** Usable workspace size for the current viewport and breakpoint. */
export function workspaceSize(): { width: number; height: number } {
  if (typeof window === "undefined") return { width: 1200, height: 760 };
  const width = window.innerWidth;
  const mobile = width < 768;
  const taskbar = mobile ? 0 : TASKBAR_WIDTH;
  const bottom = mobile ? MOBILE_TABBAR_HEIGHT : 0;
  return {
    width: Math.max(WINDOW_MIN_WIDTH, width - taskbar),
    height: Math.max(WINDOW_MIN_HEIGHT, window.innerHeight - bottom),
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
  const step = (index % 6) * 28;
  return { x: 48 + step, y: 36 + step, width, height };
}
