import { useSyncExternalStore } from "react";
import { create } from "zustand";
import { persist } from "zustand/middleware";

/**
 * Client-side settings owned by the settings module and consumed by the
 * shell (docs/design.md "settings.*"). Persisted in localStorage under one key
 * shaped like the server-side namespace `settings.*`; once a settings API
 * lands this store is the only place that has to change.
 */
export const SETTINGS_STORAGE_KEY = "nastra.settings";

/** Widget ids shipped by the shell, in the order the settings list shows them. */
export const WIDGET_IDS = [
  "status",
  "network",
  "disk_io",
  "space",
  "system",
  "modules",
] as const;
export type WidgetId = (typeof WIDGET_IDS)[number];

/**
 * Window chrome mode (设置 → 外观 → 窗口模式). Both modes share the same
 * theme tokens; only the titlebar controls differ: classic = icon buttons on
 * the right, modern = traffic lights on the left.
 */
export const WINDOW_MODES = ["classic", "modern"] as const;
export type WindowMode = (typeof WINDOW_MODES)[number];

export const THEME_PREFERENCES = ["light", "dark", "system"] as const;
export type ThemePreference = (typeof THEME_PREFERENCES)[number];

export const LAYOUT_RESET_EVENT = "nastra:reset-layout";

export function requestLayoutReset(): void {
  if (typeof window !== "undefined") {
    window.dispatchEvent(new Event(LAYOUT_RESET_EVENT));
  }
}

/* ── Appearance settings (settings.appearance, docs/design.md) ───────── */

export type ThemeName = "light" | "dark";

/** How the picture fills the desktop; maps to CSS object-fit / background-size. */
export type WallpaperFit = "cover" | "contain" | "fill" | "tile" | "center";

export const WALLPAPER_FITS: readonly WallpaperFit[] = [
  "cover",
  "contain",
  "fill",
  "tile",
  "center",
];

export const WALLPAPER_RESOLUTIONS = ["1920x1080", "3840x2160"] as const;
export type WallpaperResolution = (typeof WALLPAPER_RESOLUTIONS)[number];

/** Canvas particle effects shared with the shell's DesktopWallpaper. */
export const DECOR_EFFECTS = ["snow", "blossom", "ginkgo", "maple", "redPaper"] as const;
export type DecorEffectId = (typeof DECOR_EFFECTS)[number];

export interface BingWallpaperConfig {
  type: "bing";
  resolution: WallpaperResolution;
}

export interface ImageWallpaperConfig {
  type: "image";
  /** API path (`/api/v1/system/wallpaper/file/...`) or any URL the browser can load. */
  url: string;
  fit: WallpaperFit;
  /** Original filename, for the settings page only. */
  name?: string;
}

export interface VideoWallpaperConfig {
  type: "video";
  url: string;
  fit: WallpaperFit;
  /** Poster frame URL returned by the upload endpoint, when one exists. */
  poster?: string | null;
  name?: string;
}

/** Built-in CSS wallpapers (docs/design.md v0.6 "壁纸系统"). */
export const WALLPAPER_PRESETS = ["paper", "mist", "charcoal"] as const;
export type WallpaperPresetId = (typeof WALLPAPER_PRESETS)[number];

/** CSS background layers per preset; all are gradients, no image assets. */
export const PRESET_BACKGROUNDS: Record<WallpaperPresetId, string> = {
  // 暖灰纸纹: warm grey paper with faint horizontal/vertical fibres.
  paper:
    "repeating-linear-gradient(0deg, rgba(120,113,108,0.05) 0 1px, transparent 1px 5px), repeating-linear-gradient(90deg, rgba(120,113,108,0.06) 0 1px, transparent 1px 7px), radial-gradient(circle at 30% 20%, #f5f5f4 0%, #e7e5e4 55%, #d6d3d1 100%)",
  // 浅雾渐变: soft pale mist gradient.
  mist: "linear-gradient(160deg, #e2e8f0 0%, #f1f5f9 42%, #cbd5e1 100%)",
  // 深炭极简: deep charcoal with a faint top glow.
  charcoal: "radial-gradient(circle at 50% 0%, #27272a 0%, #09090b 70%)",
};

export const PRESET_FALLBACK_COLOR: Record<WallpaperPresetId, string> = {
  paper: "#e7e5e4",
  mist: "#e2e8f0",
  charcoal: "#09090b",
};

export interface PresetWallpaperConfig {
  type: "preset";
  preset: WallpaperPresetId;
  /** Blur the backdrop layer. */
  blur: boolean;
  /** Dark vignette overlay. */
  vignette: boolean;
}

export interface DecorWallpaperConfig {
  type: "decor";
  effect: DecorEffectId;
  /** Particle count multiplier, 0.2–3. */
  intensity: number;
  /** Fall speed multiplier, 0.2–3. */
  speed: number;
  /** Particle colour, or "auto" for the effect's theme-aware default. */
  color: string;
  enabled: boolean;
  /** CSS background painted under the canvas. */
  backdrop: string;
}

export type WallpaperConfig =
  | BingWallpaperConfig
  | ImageWallpaperConfig
  | VideoWallpaperConfig
  | PresetWallpaperConfig
  | DecorWallpaperConfig;

/** Legacy wallpapers removed in favor of a single theme-agnostic config. */
export const WALLPAPER_TYPES = ["bing", "image", "video", "preset", "decor"] as const;

export function isWallpaperConfig(value: unknown): value is WallpaperConfig {
  if (!value || typeof value !== "object") return false;
  const type = (value as { type?: unknown }).type;
  return typeof type === "string" && (WALLPAPER_TYPES as readonly string[]).includes(type);
}

export const DEFAULT_DECOR_BACKDROP = "linear-gradient(135deg, #0f172a 0%, #1e293b 100%)";

/** Bing daily image is the default wallpaper (one config, follows the theme). */
export const DEFAULT_WALLPAPER: WallpaperConfig = {
  type: "bing",
  resolution: "1920x1080",
};

export function defaultDecorConfig(): DecorWallpaperConfig {
  return {
    type: "decor",
    effect: "snow",
    intensity: 1,
    speed: 1,
    color: "auto",
    enabled: true,
    backdrop: DEFAULT_DECOR_BACKDROP,
  };
}

/** A sensible starter config for each source the settings page offers. */
export function defaultWallpaperFor(source: WallpaperConfig["type"]): WallpaperConfig {
  switch (source) {
    case "bing":
      return { type: "bing", resolution: "1920x1080" };
    case "image":
      return { type: "image", url: "", fit: "cover" };
    case "video":
      return { type: "video", url: "", fit: "cover", poster: null };
    case "preset":
      return { type: "preset", preset: "paper", blur: false, vignette: false };
    case "decor":
      return defaultDecorConfig();
  }
}

export interface ClientSettings {
  /** settings.widgets.enabled[] — widget ids shown on the desktop. */
  widgets: { enabled: string[]; collapsed: boolean };
  appearance: {
    /** settings.appearance.customIcons[appId] = url */
    customIcons: Record<string, string>;
    /** settings.appearance.wallpaper — one config for light and dark */
    wallpaper: WallpaperConfig;
    /** settings.appearance.windowMode — classic | modern titlebar */
    windowMode: WindowMode;
    /** settings.appearance.theme — explicit colour scheme or system */
    theme: ThemePreference;
  };
}

export const DEFAULT_SETTINGS: ClientSettings = {
  widgets: { enabled: [...WIDGET_IDS], collapsed: false },
  appearance: {
    customIcons: {},
    wallpaper: DEFAULT_WALLPAPER,
    windowMode: "modern",
    theme: "system",
  },
};

interface SettingsStoreState extends ClientSettings {
  setWidgetEnabled: (id: string, enabled: boolean) => void;
  toggleWidget: (id: string) => void;
  setWidgetsCollapsed: (collapsed: boolean) => void;
  setCustomIcon: (appId: string, url: string | null) => void;
  /** Replace the single wallpaper config. */
  setWallpaper: (config: WallpaperConfig) => void;
  /** Switch the window titlebar mode (classic / modern). */
  setWindowMode: (mode: WindowMode) => void;
  /** Set the colour-scheme preference. */
  setThemePreference: (theme: ThemePreference) => void;
}

export const useSettingsStore = create<SettingsStoreState>()(
  persist(
    (set) => ({
      ...DEFAULT_SETTINGS,

      setWidgetEnabled: (id, enabled) =>
        set((state) => {
          const rest = state.widgets.enabled.filter((entry) => entry !== id);
          return { widgets: { ...state.widgets, enabled: enabled ? [...rest, id] : rest } };
        }),

      toggleWidget: (id) =>
        set((state) => {
          const wasEnabled = state.widgets.enabled.includes(id);
          const rest = state.widgets.enabled.filter((entry) => entry !== id);
          return {
            widgets: { ...state.widgets, enabled: wasEnabled ? rest : [...rest, id] },
          };
        }),

      setWidgetsCollapsed: (collapsed) =>
        set((state) => ({ widgets: { ...state.widgets, collapsed } })),

      setCustomIcon: (appId, url) =>
        set((state) => {
          const customIcons = { ...state.appearance.customIcons };
          const trimmed = url?.trim() ?? "";
          if (trimmed) customIcons[appId] = trimmed;
          else delete customIcons[appId];
          return { appearance: { ...state.appearance, customIcons } };
        }),

      setWallpaper: (config) =>
        set((state) => ({
          appearance: { ...state.appearance, wallpaper: config },
        })),

      setWindowMode: (windowMode) =>
        set((state) => ({ appearance: { ...state.appearance, windowMode } })),

      setThemePreference: (theme) =>
        set((state) => ({ appearance: { ...state.appearance, theme } })),
    }),
    {
      name: SETTINGS_STORAGE_KEY,
      // v0 stored only the original two widgets; v1 appends resource widgets.
      // v2 renames the settings-owned `desktop` slice to `appearance` and
      // imports the old shell theme preference without discarding user data.
      version: 2,
      migrate: (persisted, version) => {
        const state = persisted as
          | {
              widgets?: { enabled?: string[]; collapsed?: boolean };
              desktop?: Partial<ClientSettings["appearance"]>;
              appearance?: Partial<ClientSettings["appearance"]>;
            }
          | undefined;
        if (!state) return state;

        let migrated = state;
        if (version < 1 && state.widgets?.enabled) {
          migrated = {
            ...migrated,
            widgets: {
              ...state.widgets,
              enabled: Array.from(new Set([...state.widgets.enabled, ...WIDGET_IDS])),
            },
          };
        }
        if (version < 2) {
          let legacyTheme: ThemePreference = "system";
          try {
            const rawShell =
              typeof window === "undefined" ? null : window.localStorage.getItem("nastra.windows");
            const shellTheme = rawShell ? JSON.parse(rawShell)?.state?.ui?.theme : undefined;
            if ((THEME_PREFERENCES as readonly unknown[]).includes(shellTheme)) {
              legacyTheme = shellTheme as ThemePreference;
            }
          } catch {
            // Ignore malformed legacy storage and retain the default theme.
          }
          const savedTheme = state.appearance?.theme;
          const theme =
            typeof savedTheme === "string" &&
            (THEME_PREFERENCES as readonly string[]).includes(savedTheme)
              ? (savedTheme as ThemePreference)
              : legacyTheme;
          migrated = {
            ...migrated,
            appearance: { ...state.desktop, ...state.appearance, theme },
          };
        }
        return migrated;
      },
      // Merge field by field so a stored blob missing a newer key still gets
      // the defaults, and the actions on the state are never overwritten.
      merge: (persisted, current) => {
        const stored = persisted as
          | {
              widgets?: Partial<ClientSettings["widgets"]>;
              appearance?: Partial<ClientSettings["appearance"]>;
              /** Legacy key retained only to migrate older local storage. */
              desktop?: Partial<ClientSettings["appearance"]>;
            }
          | undefined;
        const appearance = stored?.appearance ?? stored?.desktop;
        // Wallpaper is one config shared by light and dark. Older blobs stored
        // { light, dark } slots; select the current system scheme on migration.
        const rawWallpaper = appearance?.wallpaper as unknown;
        let wallpaper: WallpaperConfig = current.appearance.wallpaper;
        if (isWallpaperConfig(rawWallpaper)) {
          wallpaper = rawWallpaper;
        } else if (rawWallpaper && typeof rawWallpaper === "object") {
          const legacy = rawWallpaper as { light?: unknown; dark?: unknown };
          const prefersDark =
            typeof window !== "undefined" &&
            typeof window.matchMedia === "function" &&
            window.matchMedia("(prefers-color-scheme: dark)").matches;
          const picked = prefersDark ? legacy.dark : legacy.light;
          if (isWallpaperConfig(picked)) wallpaper = picked;
        }
        const theme = appearance?.theme;
        return {
          ...current,
          widgets: {
            enabled: stored?.widgets?.enabled ?? current.widgets.enabled,
            collapsed: stored?.widgets?.collapsed ?? current.widgets.collapsed,
          },
          appearance: {
            customIcons: appearance?.customIcons ?? current.appearance.customIcons,
            wallpaper,
            windowMode: appearance?.windowMode ?? current.appearance.windowMode,
            theme:
              typeof theme === "string" &&
              (THEME_PREFERENCES as readonly string[]).includes(theme)
                ? (theme as ThemePreference)
                : current.appearance.theme,
          },
        };
      },
    },
  ),
);

/**
 * Widgets slice used by the shell: `enabledIds` (persisted) and `toggle`.
 * Backed by the settings store so the shell and the settings page agree.
 */
export function useWidgetsStore(): {
  enabledIds: string[];
  toggle: (id: string) => void;
  collapsed: boolean;
  setCollapsed: (collapsed: boolean) => void;
} {
  const enabledIds = useSettingsStore((state) => state.widgets.enabled);
  const toggle = useSettingsStore((state) => state.toggleWidget);
  const collapsed = useSettingsStore((state) => state.widgets.collapsed);
  const setCollapsed = useSettingsStore((state) => state.setWidgetsCollapsed);
  return { enabledIds, toggle, collapsed, setCollapsed };
}

/* ── Theme detection and the wallpaper slice ──────────────────────────── */

const DARK_SCHEME_QUERY = "(prefers-color-scheme: dark)";

function subscribeTheme(onChange: () => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return () => {};
  }
  const query = window.matchMedia(DARK_SCHEME_QUERY);
  query.addEventListener("change", onChange);
  return () => query.removeEventListener("change", onChange);
}

function currentTheme(): ThemeName {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return "light";
  }
  return window.matchMedia(DARK_SCHEME_QUERY).matches ? "dark" : "light";
}

/** The system colour scheme, updated live when the OS switches. */
export function useResolvedTheme(): ThemeName {
  return useSyncExternalStore(subscribeTheme, currentTheme, () => "light");
}

export interface WallpaperStore {
  /** Single theme-agnostic wallpaper config. */
  config: WallpaperConfig;
  setWallpaper: (config: WallpaperConfig) => void;
}

/**
 * Wallpaper slice (settings.appearance.wallpaper). Backed by the persisted
 * settings store; the same wallpaper applies in light and dark themes.
 */
export function useWallpaperStore(): WallpaperStore {
  const config = useSettingsStore((state) => state.appearance.wallpaper);
  const setWallpaper = useSettingsStore((state) => state.setWallpaper);
  return { config, setWallpaper };
}
