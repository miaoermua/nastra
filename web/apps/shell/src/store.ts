import { create } from "zustand";
import type { SystemResources } from "@nastra/api";

export { useWindowStore } from "./stores/useWindowStore";
export { useShellStore } from "./stores/useShellStore";
export { useTaskbarStore } from "./stores/useTaskbarStore";
export { useTopBarStore } from "./stores/useTopBarStore";
export {
  LAUNCHER_CATEGORIES,
  useLauncherStore,
  type LauncherCategory,
} from "./stores/useLauncherStore";
export {
  APP_CATEGORIES,
  DEFAULT_PINNED,
  MODULE_KEYS,
  PERSIST_VERSION,
  SHELL_STORAGE_KEY,
  type AppCategory,
  type IconState,
  type ModuleKey,
  type OpenMode,
  type PersistedState,
  type ThemePreference,
  type WidgetId,
  type WindowState,
} from "./stores/persist";

/** One point in the resource monitor's time-series charts. */
export interface ResourceSample {
  /** Unix epoch seconds of the snapshot. */
  timestamp: number;
  cpu_percent: number;
  memory_percent: number;
}

/** Samples kept for the charts: 60 ticks at the 2s poll interval = 2 minutes. */
export const RESOURCE_HISTORY_LIMIT = 60;

export type ResourceTab = "overview" | "processes" | "tasks";

/** Structured polling failure so every consumer can translate by error code. */
export interface ResourceError {
  code: string;
  message: string;
  status?: number;
}

interface ResourcesStore {
  /** Latest snapshot from GET /api/v1/system/resources. */
  latest: SystemResources | null;
  /** Rolling window of chart samples, oldest first. */
  history: ResourceSample[];
  /** Last polling error, cleared by the next successful snapshot. */
  error: ResourceError | null;
  /** Sidebar section selected in the resource monitor window. */
  tab: ResourceTab;
  push: (snapshot: SystemResources) => void;
  setError: (error: ResourceError | null) => void;
  setTab: (tab: ResourceTab) => void;
  reset: () => void;
}

/**
 * Resource monitor slice (docs/design.md). Kept out of the window store so
 * samples only re-render the process/chart views, not the desktop.
 */
export const useResourcesStore = create<ResourcesStore>((set) => ({
  latest: null,
  history: [],
  error: null,
  tab: "overview",

  push: (snapshot) =>
    set((state) => {
      const { total_bytes, used_bytes } = snapshot.memory;
      const memory_percent = total_bytes > 0 ? (used_bytes / total_bytes) * 100 : 0;
      const sample: ResourceSample = {
        timestamp: snapshot.timestamp,
        cpu_percent: snapshot.cpu.total_percent,
        memory_percent,
      };
      return {
        latest: snapshot,
        history: [...state.history, sample].slice(-RESOURCE_HISTORY_LIMIT),
        error: null,
      };
    }),

  setError: (error) => set({ error }),
  setTab: (tab) => set({ tab }),
  reset: () => set({ latest: null, history: [], error: null, tab: "overview" }),
}));
