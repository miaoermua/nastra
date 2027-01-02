import { useEffect } from "react";
import { useResolvedTheme, useSettingsStore, useWallpaperStore } from "@nastra/settings/store";
import { useShellStore } from "../stores/useShellStore";

/**
 * The theme actually in effect: explicit light/dark preference, or the
 * system colour scheme when set to "system".
 */
export function useEffectiveTheme(): "light" | "dark" {
  const preference = useSettingsStore((state) => state.appearance.theme);
  const system = useResolvedTheme();
  if (preference === "system") return system;
  return preference;
}

/**
 * Applies the effective theme to <html> as the `.dark` class so Tailwind's
 * `dark:` variant and the shell chrome agree on one theme.
 */
export function useApplyTheme(): void {
  const effective = useEffectiveTheme();
  useEffect(() => {
    const root = document.documentElement;
    root.classList.toggle("dark", effective === "dark");
    root.style.colorScheme = effective;
  }, [effective]);
}

/**
 * Keeps the shell-persisted `desktop.wallpaper` / `ui.wallpaper` mirror in
 * sync with the wallpaper config owned by the settings module.
 */
export function useWallpaperMirror(): void {
  const { config } = useWallpaperStore();
  useEffect(() => {
    useShellStore.getState().setMirroredWallpaper(config);
  }, [config]);
}
