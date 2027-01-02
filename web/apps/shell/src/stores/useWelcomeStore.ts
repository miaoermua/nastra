import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";

const LEGACY_WELCOME_STORAGE_KEY = "nastra.quickstart";

const welcomeStorage = createJSONStorage(() => ({
  getItem: (name: string) => {
    const current = localStorage.getItem(name);
    if (current !== null || name !== WELCOME_STORAGE_KEY) return current;

    const legacy = localStorage.getItem(LEGACY_WELCOME_STORAGE_KEY);
    if (legacy !== null) {
      localStorage.setItem(name, legacy);
      localStorage.removeItem(LEGACY_WELCOME_STORAGE_KEY);
    }
    return legacy;
  },
  setItem: (name: string, value: string) => localStorage.setItem(name, value),
  removeItem: (name: string) => localStorage.removeItem(name),
}));

/** Sidebar views of Welcome Center (docs/design.md "欢迎中心"). */
export const WELCOME_VIEWS = ["welcome", "changelog"] as const;
export type WelcomeView = (typeof WELCOME_VIEWS)[number];

export const WELCOME_STORAGE_KEY = "nastra.welcome";

interface WelcomeState {
  /** Sidebar view shared by WelcomeNav (window chrome) and WelcomePage. */
  view: WelcomeView;
  /** Open Welcome Center by itself when the desktop loads. */
  autoOpen: boolean;
  setView: (view: WelcomeView) => void;
  setAutoOpen: (autoOpen: boolean) => void;
}

/**
 * Welcome Center state: the current view and the "open at startup" switch. Both
 * are persisted so the window behaves the same on the next desktop load.
 */
export const useWelcomeStore = create<WelcomeState>()(
  persist(
    (set) => ({
      view: "welcome",
      autoOpen: true,
      setView: (view) => set({ view }),
      setAutoOpen: (autoOpen) => set({ autoOpen }),
    }),
    { name: WELCOME_STORAGE_KEY, storage: welcomeStorage },
  ),
);
