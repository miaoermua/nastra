import { useEffect } from "react";
import { useLauncherStore } from "../stores/useLauncherStore";

/**
 * Global shell hotkeys (docs/design.md "启动台 Launcher"):
 * ⌘K / Ctrl+K toggles the Launcher from anywhere, focusing its search box.
 * Registered once by the shell layout so every entry point shares it.
 */
export function useHotkeys(): void {
  useEffect(() => {
    function onKey(event: KeyboardEvent): void {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        useLauncherStore.getState().toggleLauncher();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
}
