import { useShellStore } from "./useShellStore";
import type { ThemePreference } from "./persist";

/**
 * Shell chrome state that used to live in the top bar: the UI theme
 * preference and the app properties dialog shared by the taskbar item menu
 * and the desktop icon menu (docs/design.md v0.6 — the top bar is gone,
 * the shell is taskbar + desktop canvas + launcher only).
 */
export function useTopBarStore(): {
  theme: ThemePreference;
  setTheme: (theme: ThemePreference) => void;
  propertiesApp: string | null;
  openProperties: (appId: string) => void;
  closeProperties: () => void;
} {
  const theme = useShellStore((state) => state.ui.theme);
  const setTheme = useShellStore((state) => state.setTheme);
  const propertiesApp = useShellStore((state) => state.propertiesApp);
  const openProperties = useShellStore((state) => state.openProperties);
  const closeProperties = useShellStore((state) => state.closeProperties);
  return {
    theme,
    setTheme,
    propertiesApp,
    openProperties,
    closeProperties,
  };
}
