import { create } from "zustand";

/** Category tabs of the App drawer (docs/design.md "启动台 Launcher"). */
export const LAUNCHER_CATEGORIES = ["all", "system", "storage", "tools"] as const;
export type LauncherCategory = (typeof LAUNCHER_CATEGORIES)[number];

interface LauncherState {
  open: boolean;
  query: string;
  category: LauncherCategory;
  /** Keyboard-selected grid cell (index into the filtered app list). */
  selectedIndex: number;
  openLauncher: () => void;
  closeLauncher: () => void;
  toggleLauncher: () => void;
  setQuery: (query: string) => void;
  setCategory: (category: LauncherCategory) => void;
  setSelectedIndex: (index: number) => void;
}

/** Ephemeral Launchpad state; not persisted. */
export const useLauncherStore = create<LauncherState>((set, get) => ({
  open: false,
  query: "",
  category: "all",
  selectedIndex: 0,

  openLauncher: () =>
    set({ open: true, query: "", category: "all", selectedIndex: 0 }),
  closeLauncher: () => set({ open: false }),
  toggleLauncher: () => {
    const state = get();
    if (state.open) set({ open: false });
    else set({ open: true, query: "", category: "all", selectedIndex: 0 });
  },
  setQuery: (query) => set({ query, selectedIndex: 0 }),
  setCategory: (category) => set({ category, selectedIndex: 0 }),
  setSelectedIndex: (selectedIndex) => set({ selectedIndex }),
}));
