import { create } from "zustand";

export type ModuleKey = "dashboard" | "services" | "logs" | "files" | "settings";

export interface WindowState {
  key: ModuleKey;
  title: string;
}

interface WindowStore {
  /** Open windows in z-order; the last one is on top. */
  windows: WindowState[];
  activeKey: ModuleKey | null;
  openWindow: (key: ModuleKey, title: string) => void;
  closeWindow: (key: ModuleKey) => void;
  setActive: (key: ModuleKey) => void;
}

/**
 * Minimal window manager (docs/web.md: the shell owns windows, modules do not
 * know where they are rendered). Closing a window unmounts its page, which is
 * how subscriptions and timers get released.
 */
export const useWindowStore = create<WindowStore>((set) => ({
  windows: [],
  activeKey: null,
  openWindow: (key, title) =>
    set((state) => {
      if (state.windows.some((w) => w.key === key)) {
        return { activeKey: key };
      }
      return { windows: [...state.windows, { key, title }], activeKey: key };
    }),
  closeWindow: (key) =>
    set((state) => {
      const windows = state.windows.filter((w) => w.key !== key);
      const activeKey =
        state.activeKey === key ? (windows.at(-1)?.key ?? null) : state.activeKey;
      return { windows, activeKey };
    }),
  setActive: (key) => set({ activeKey: key }),
}));