import { useShellStore } from "./useShellStore";
import type { ThemePreference } from "./persist";

/**
 * Top bar state (docs/design.md "顶部栏"): the macOS drawer layout, the UI
 * theme preference, the resource capsule popover, and the properties dialog
 * shared by the taskbar and the desktop icon menu.
 */
export function useTopBarStore(): {
  layout: "macos-drawer";
  theme: ThemePreference;
  setTheme: (theme: ThemePreference) => void;
  resourcePopoverOpen: boolean;
  setResourcePopoverOpen: (open: boolean) => void;
  propertiesApp: string | null;
  openProperties: (appId: string) => void;
  closeProperties: () => void;
} {
  const layout = useShellStore((state) => state.topbar.layout);
  const theme = useShellStore((state) => state.ui.theme);
  const setTheme = useShellStore((state) => state.setTheme);
  const resourcePopoverOpen = useShellStore((state) => state.resourcePopoverOpen);
  const setResourcePopoverOpen = useShellStore((state) => state.setResourcePopoverOpen);
  const propertiesApp = useShellStore((state) => state.propertiesApp);
  const openProperties = useShellStore((state) => state.openProperties);
  const closeProperties = useShellStore((state) => state.closeProperties);
  return {
    layout,
    theme,
    setTheme,
    resourcePopoverOpen,
    setResourcePopoverOpen,
    propertiesApp,
    openProperties,
    closeProperties,
  };
}
