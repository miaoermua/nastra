import { useShellStore } from "./useShellStore";

/** Shell-owned app properties dialog state, shared by taskbar and desktop menus. */
export function useTopBarStore(): {
  propertiesApp: string | null;
  openProperties: (appId: string) => void;
  closeProperties: () => void;
} {
  const propertiesApp = useShellStore((state) => state.propertiesApp);
  const openProperties = useShellStore((state) => state.openProperties);
  const closeProperties = useShellStore((state) => state.closeProperties);
  return { propertiesApp, openProperties, closeProperties };
}
