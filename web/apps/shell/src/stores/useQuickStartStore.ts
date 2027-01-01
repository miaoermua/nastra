import { create } from "zustand";
import { persist } from "zustand/middleware";

/** Sidebar views of the quick start window (docs/design.md "快速开始"). */
export const QUICK_START_VIEWS = ["welcome", "changelog"] as const;
export type QuickStartView = (typeof QUICK_START_VIEWS)[number];

export const QUICK_START_STORAGE_KEY = "nastra.quickstart";

interface QuickStartState {
  /** Sidebar view shared by QuickStartNav (window chrome) and QuickStartPage. */
  view: QuickStartView;
  /** Open the quick start window by itself when the desktop loads. */
  autoOpen: boolean;
  setView: (view: QuickStartView) => void;
  setAutoOpen: (autoOpen: boolean) => void;
}

/**
 * Quick start state: the current view and the "open at startup" switch. Both
 * are persisted so the window behaves the same on the next desktop load.
 */
export const useQuickStartStore = create<QuickStartState>()(
  persist(
    (set) => ({
      view: "welcome",
      autoOpen: true,
      setView: (view) => set({ view }),
      setAutoOpen: (autoOpen) => set({ autoOpen }),
    }),
    { name: QUICK_START_STORAGE_KEY },
  ),
);
