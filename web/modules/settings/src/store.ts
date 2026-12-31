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
export const WIDGET_IDS = ["system", "modules"] as const;

/* ── Wallpaper (settings.desktop.wallpaper, docs/design.md) ───────────── */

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

/** Solid colour or CSS gradient in `value` (docs/design.md table). */
export interface ColorWallpaperConfig {
  type: "color";
  /** CSS background value: a colour or a `linear-gradient(...)` string. */
  value: string;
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
  | ColorWallpaperConfig
  | DecorWallpaperConfig;

/** Per-theme wallpaper slots; the shell picks one from `prefers-color-scheme`. */
export interface WallpaperSettings {
  light: WallpaperConfig;
  dark: WallpaperConfig;
}

export const DEFAULT_DECOR_BACKDROP = "linear-gradient(135deg, #0f172a 0%, #1e293b 100%)";
export const DEFAULT_GRADIENT = "linear-gradient(135deg, #667eea 0%, #764ba2 100%)";

/** Bing daily image is the default source for both themes. */
export const DEFAULT_WALLPAPER: WallpaperSettings = {
  light: { type: "bing", resolution: "1920x1080" },
  dark: { type: "bing", resolution: "1920x1080" },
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
    case "color":
      return { type: "color", value: "#1e293b" };
    case "decor":
      return defaultDecorConfig();
  }
}

export interface ClientSettings {
  /** settings.widgets.enabled[] — widget ids shown on the desktop. */
  widgets: { enabled: string[] };
  desktop: {
    /** settings.desktop.customIcons[appId] = url */
    customIcons: Record<string, string>;
    /** settings.desktop.wallpaper.light / .dark */
    wallpaper: WallpaperSettings;
  };
}

export const DEFAULT_SETTINGS: ClientSettings = {
  widgets: { enabled: [...WIDGET_IDS] },
  desktop: { customIcons: {}, wallpaper: DEFAULT_WALLPAPER },
};

interface SettingsStoreState extends ClientSettings {
  setWidgetEnabled: (id: string, enabled: boolean) => void;
  toggleWidget: (id: string) => void;
  setCustomIcon: (appId: string, url: string | null) => void;
  /** Write the wallpaper config for one theme slot (light or dark). */
  setWallpaper: (slot: ThemeName, config: WallpaperConfig) => void;
}

export const useSettingsStore = create<SettingsStoreState>()(
  persist(
    (set) => ({
      ...DEFAULT_SETTINGS,

      setWidgetEnabled: (id, enabled) =>
        set((state) => {
          const rest = state.widgets.enabled.filter((entry) => entry !== id);
          return { widgets: { enabled: enabled ? [...rest, id] : rest } };
        }),

      toggleWidget: (id) =>
        set((state) => {
          const wasEnabled = state.widgets.enabled.includes(id);
          const rest = state.widgets.enabled.filter((entry) => entry !== id);
          return { widgets: { enabled: wasEnabled ? rest : [...rest, id] } };
        }),

      setCustomIcon: (appId, url) =>
        set((state) => {
          const customIcons = { ...state.desktop.customIcons };
          const trimmed = url?.trim() ?? "";
          if (trimmed) customIcons[appId] = trimmed;
          else delete customIcons[appId];
          return { desktop: { ...state.desktop, customIcons } };
        }),

      setWallpaper: (slot, config) =>
        set((state) => ({
          desktop: {
            ...state.desktop,
            wallpaper: { ...state.desktop.wallpaper, [slot]: config },
          },
        })),
    }),
    {
      name: SETTINGS_STORAGE_KEY,
      // Merge field by field so a stored blob missing a newer key still gets
      // the defaults, and the actions on the state are never overwritten.
      merge: (persisted, current) => {
        const stored = persisted as
          | {
              widgets?: Partial<ClientSettings["widgets"]>;
              desktop?: Partial<ClientSettings["desktop"]>;
            }
          | undefined;
        const wallpaper = stored?.desktop?.wallpaper;
        return {
          ...current,
          widgets: { enabled: stored?.widgets?.enabled ?? current.widgets.enabled },
          desktop: {
            customIcons: stored?.desktop?.customIcons ?? current.desktop.customIcons,
            wallpaper: {
              light: wallpaper?.light ?? current.desktop.wallpaper.light,
              dark: wallpaper?.dark ?? current.desktop.wallpaper.dark,
            },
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
} {
  const enabledIds = useSettingsStore((state) => state.widgets.enabled);
  const toggle = useSettingsStore((state) => state.toggleWidget);
  return { enabledIds, toggle };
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
  light: WallpaperConfig;
  dark: WallpaperConfig;
  /** Active system theme, which selects `light` or `dark`. */
  theme: ThemeName;
  /** The config currently in effect for this theme. */
  active: WallpaperConfig;
  setWallpaper: (slot: ThemeName, config: WallpaperConfig) => void;
}

/**
 * Wallpaper slice (settings.desktop.wallpaper). Backed by the persisted
 * settings store; `active` follows the system theme automatically.
 */
export function useWallpaperStore(): WallpaperStore {
  const wallpaper = useSettingsStore((state) => state.desktop.wallpaper);
  const setWallpaper = useSettingsStore((state) => state.setWallpaper);
  const theme = useResolvedTheme();
  return {
    light: wallpaper.light,
    dark: wallpaper.dark,
    theme,
    active: theme === "dark" ? wallpaper.dark : wallpaper.light,
    setWallpaper,
  };
}
