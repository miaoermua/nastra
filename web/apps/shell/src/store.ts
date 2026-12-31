import { create } from "zustand";

export type ModuleKey = "dashboard" | "services" | "logs" | "files" | "settings";

/** How an app opens: embedded in the shell window, or a new browser tab
 * (docs/design.md). Remembered per icon for the session. */
export type OpenMode = "window" | "tab";

export type WidgetId = "system" | "modules";

export interface WindowState {
  key: ModuleKey;
  title: string;
  minimized: boolean;
}

interface ShellStore {
  /** Open windows in z-order; the last one is on top. */
  windows: WindowState[];
  activeKey: ModuleKey | null;
  /** Per-icon open mode; missing means the default ("window"). */
  openModes: Partial<Record<ModuleKey, OpenMode>>;
  /** Icons hidden from the desktop via the context menu (session only). */
  hiddenIcons: ModuleKey[];
  /** Desktop icon order; dragging reorders (session only). */
  iconOrder: ModuleKey[] | null;
  /** Widget column order; dragging swaps positions. */
  widgetOrder: WidgetId[];
  taskManagerOpen: boolean;

  openWindow: (key: ModuleKey, title: string) => void;
  closeWindow: (key: ModuleKey) => void;
  setActive: (key: ModuleKey) => void;
  minimizeWindow: (key: ModuleKey) => void;
  restoreWindow: (key: ModuleKey) => void;
  setOpenMode: (key: ModuleKey, mode: OpenMode) => void;
  hideIcon: (key: ModuleKey) => void;
  setIconOrder: (order: ModuleKey[]) => void;
  moveWidget: (from: WidgetId, to: WidgetId) => void;
  setTaskManagerOpen: (open: boolean) => void;
}

/**
 * Window manager (docs/web.md: the shell owns windows, modules do not know
 * where they are rendered). Closing a window unmounts its page, which is how
 * subscriptions and timers get released.
 */
export const useWindowStore = create<ShellStore>((set) => ({
  windows: [],
  activeKey: null,
  openModes: {},
  hiddenIcons: [],
  iconOrder: null,
  widgetOrder: ["system", "modules"],
  taskManagerOpen: false,

  openWindow: (key, title) =>
    set((state) => {
      if (state.windows.some((w) => w.key === key)) {
        return {
          windows: state.windows.map((w) =>
            w.key === key ? { ...w, minimized: false } : w,
          ),
          activeKey: key,
        };
      }
      return { windows: [...state.windows, { key, title, minimized: false }], activeKey: key };
    }),

  closeWindow: (key) =>
    set((state) => {
      const windows = state.windows.filter((w) => w.key !== key);
      const activeKey =
        state.activeKey === key ? (windows.at(-1)?.key ?? null) : state.activeKey;
      return { windows, activeKey };
    }),

  setActive: (key) => set({ activeKey: key }),

  minimizeWindow: (key) =>
    set((state) => ({
      windows: state.windows.map((w) => (w.key === key ? { ...w, minimized: true } : w)),
      activeKey: state.activeKey === key ? (state.windows.filter((w) => w.key !== key && !w.minimized).at(-1)?.key ?? null) : state.activeKey,
    })),

  restoreWindow: (key) =>
    set((state) => ({
      windows: state.windows.map((w) => (w.key === key ? { ...w, minimized: false } : w)),
      activeKey: key,
    })),

  setOpenMode: (key, mode) =>
    set((state) => ({ openModes: { ...state.openModes, [key]: mode } })),

  hideIcon: (key) =>
    set((state) => ({ hiddenIcons: [...state.hiddenIcons, key] })),

  setIconOrder: (order) => set({ iconOrder: order }),

  moveWidget: (from, to) =>
    set((state) => {
      const order = [...state.widgetOrder];
      const fromIndex = order.indexOf(from);
      const toIndex = order.indexOf(to);
      if (fromIndex < 0 || toIndex < 0) return state;
      order[fromIndex] = to;
      order[toIndex] = from;
      return { widgetOrder: order };
    }),

  setTaskManagerOpen: (open) => set({ taskManagerOpen: open }),
}));