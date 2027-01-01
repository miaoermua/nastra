import { useShellStore } from "./useShellStore";

/**
 * Window-manager slice of the shell store. `useWindowStore()` returns the
 * whole store so callers can destructure windows and actions the same way
 * they did before the v2 layout; the state itself lives in useShellStore.
 */
export const useWindowStore = useShellStore;

export type { WindowState } from "./persist";
