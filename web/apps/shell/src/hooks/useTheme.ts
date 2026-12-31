import { useEffect } from "react";
import { useResolvedTheme, useWallpaperStore } from "@nastra/settings/store";
import { useShellStore } from "../stores/useShellStore";
import type { ThemePreference } from "../stores/persist";

/**
 * The theme actually in effect: explicit light/dark preference, or the
 * system colour scheme when set to "system".
 */
export function useEffectiveTheme(): "light" | "dark" {
  const preference = useShellStore((state) => state.ui.theme);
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

export function preferenceLabelKey(preference: ThemePreference): string {
  return `userMenu.${preference}`;
}

/**
 * Keeps the shell-persisted `desktop.wallpaper` / `ui.wallpaper` mirror in
 * sync with the active wallpaper slot (the light/dark slots themselves live
 * in settings.desktop.wallpaper and stay owned by the settings module).
 */
export function useWallpaperMirror(): void {
  const effective = useEffectiveTheme();
  const { light, dark } = useWallpaperStore();
  const active = effective === "dark" ? dark : light;
  useEffect(() => {
    useShellStore.getState().setMirroredWallpaper(active);
  }, [active]);
}
