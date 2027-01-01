import { create } from "zustand";
import { persist } from "zustand/middleware";
import type { WallpaperConfig } from "@nastra/settings/store";
import {
  cascadeBounds,
  DEFAULT_ICONS,
  DEFAULT_PERSISTED,
  DEFAULT_WIDGET_ORDER,
  MODULE_KEYS,
  PERSIST_VERSION,
  SHELL_STORAGE_KEY,
  WINDOW_MIN_HEIGHT,
  WINDOW_MIN_WIDTH,
  type IconState,
  type ModuleKey,
  type OpenMode,
  type PersistedState,
  type ThemePreference,
  type WidgetId,
  type WindowState,
} from "./persist";

interface ShellState extends PersistedState {
  /* Ephemeral (not persisted) */
  activeKey: ModuleKey | null;
  openModes: Partial<Record<ModuleKey, OpenMode>>;
  widgetOrder: WidgetId[];
  /** App id whose properties dialog is open, if any. */
  propertiesApp: string | null;

  /* Windows */
  openWindow: (key: ModuleKey, opts?: { section?: string }) => void;
  closeWindow: (key: ModuleKey) => void;
  minimizeWindow: (key: ModuleKey) => void;
  minimizeAll: () => void;
  restoreWindow: (key: ModuleKey) => void;
  focusWindow: (key: ModuleKey) => void;
  setActive: (key: ModuleKey | null) => void;
  toggleMaximize: (key: ModuleKey) => void;
  moveWindow: (key: ModuleKey, x: number, y: number) => void;
  resizeWindow: (
    key: ModuleKey,
    rect: { x: number; y: number; width: number; height: number },
  ) => void;
  updateWindowSection: (key: ModuleKey, section: string) => void;

  /* Open modes, widgets, monitor, dialogs */
  setOpenMode: (key: ModuleKey, mode: OpenMode) => void;
  moveWidget: (from: WidgetId, to: WidgetId) => void;
  openProperties: (appId: string) => void;
  closeProperties: () => void;

  /* Desktop icons */
  setIconHidden: (id: string, hidden: boolean) => void;
  setIconOrder: (ids: string[]) => void;
  resetIconOrder: () => void;
  setShowIcons: (show: boolean) => void;

  /* Taskbar */
  togglePinned: (id: string) => void;
  setPinnedOrder: (ids: string[]) => void;

  /* Top bar / UI */
  setTheme: (theme: ThemePreference) => void;
  setMirroredWallpaper: (config: WallpaperConfig) => void;
  resetLayout: () => void;
}

function nextZ(windows: WindowState[]): number {
  return Math.max(0, ...windows.map((w) => w.z)) + 1;
}

function withWindow(
  windows: WindowState[],
  key: ModuleKey,
  update: (win: WindowState) => WindowState,
): WindowState[] {
  return windows.map((w) => (w.key === key ? update(w) : w));
}

/** Topmost window that is not minimized, excluding one key. */
function topmostVisible(
  windows: WindowState[],
  exclude?: ModuleKey,
): WindowState | undefined {
  return windows
    .filter((w) => w.key !== exclude && !w.minimized)
    .sort((a, b) => b.z - a.z)[0];
}

export const useShellStore = create<ShellState>()(
  persist(
    (set) => ({
      ...DEFAULT_PERSISTED,
      activeKey: null,
      openModes: {},
      widgetOrder: [...DEFAULT_WIDGET_ORDER],
      propertiesApp: null,

      openWindow: (key, opts) =>
        set((state) => {
          const existing = state.windows.find((w) => w.key === key);
          const z = nextZ(state.windows);
          if (existing) {
            return {
              activeKey: key,
              windows: withWindow(state.windows, key, (w) => ({
                ...w,
                minimized: false,
                z,
                section: opts?.section ?? w.section,
              })),
            };
          }
          const cascade = cascadeBounds(state.windows.length);
          const win: WindowState = {
            key,
            ...cascade,
            minimized: false,
            maximized: false,
            z,
            section: opts?.section,
          };
          return { activeKey: key, windows: [...state.windows, win] };
        }),

      closeWindow: (key) =>
        set((state) => {
          const windows = state.windows.filter((w) => w.key !== key);
          const activeKey =
            state.activeKey === key
              ? (topmostVisible(windows)?.key ?? null)
              : state.activeKey;
          return {
            windows,
            activeKey,
            propertiesApp: state.propertiesApp === key ? null : state.propertiesApp,
          };
        }),

      minimizeWindow: (key) =>
        set((state) => {
          const windows = withWindow(state.windows, key, (w) => ({
            ...w,
            minimized: true,
          }));
          const activeKey =
            state.activeKey === key
              ? (topmostVisible(windows, key)?.key ?? null)
              : state.activeKey;
          return { windows, activeKey };
        }),

      minimizeAll: () =>
        set((state) => ({
          windows: state.windows.map((w) => ({ ...w, minimized: true })),
          activeKey: null,
        })),

      restoreWindow: (key) =>
        set((state) => ({
          activeKey: key,
          windows: withWindow(state.windows, key, (w) => ({
            ...w,
            minimized: false,
            z: nextZ(state.windows),
          })),
        })),

      focusWindow: (key) =>
        set((state) => {
          const win = state.windows.find((w) => w.key === key);
          if (!win) return state;
          const maxZ = Math.max(0, ...state.windows.map((w) => w.z));
          if (state.activeKey === key && !win.minimized && win.z === maxZ) {
            return state;
          }
          return {
            activeKey: key,
            windows: withWindow(state.windows, key, (w) => ({
              ...w,
              minimized: false,
              z: maxZ + 1,
            })),
          };
        }),

      setActive: (key) => set({ activeKey: key }),

      toggleMaximize: (key) =>
        set((state) => ({
          windows: withWindow(state.windows, key, (w) => ({
            ...w,
            maximized: !w.maximized,
          })),
        })),

      moveWindow: (key, x, y) =>
        set((state) => ({
          windows: withWindow(state.windows, key, (w) =>
            w.maximized ? w : { ...w, x: Math.round(x), y: Math.round(y) },
          ),
        })),

      resizeWindow: (key, rect) =>
        set((state) => ({
          windows: withWindow(state.windows, key, (w) =>
            w.maximized
              ? w
              : {
                  ...w,
                  x: Math.round(rect.x),
                  y: Math.round(rect.y),
                  width: Math.max(WINDOW_MIN_WIDTH, Math.round(rect.width)),
                  height: Math.max(WINDOW_MIN_HEIGHT, Math.round(rect.height)),
                },
          ),
        })),

      updateWindowSection: (key, section) =>
        set((state) => ({
          windows: withWindow(state.windows, key, (w) =>
            w.section === section ? w : { ...w, section },
          ),
        })),

      setOpenMode: (key, mode) =>
        set((state) => ({ openModes: { ...state.openModes, [key]: mode } })),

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

      openProperties: (appId) => set({ propertiesApp: appId }),
      closeProperties: () => set({ propertiesApp: null }),

      setIconHidden: (id, hidden) =>
        set((state) => {
          const icons: IconState[] = state.desktop.icons.map((icon) =>
            icon.id === id ? { ...icon, hidden } : icon,
          );
          if (!icons.some((icon) => icon.id === id)) {
            icons.push({ id, hidden });
          }
          return { desktop: { ...state.desktop, icons } };
        }),

      setIconOrder: (ids) =>
        set((state) => {
          const known = new Map(state.desktop.icons.map((icon) => [icon.id, icon]));
          const ordered: IconState[] = [];
          for (const id of ids) {
            const icon = known.get(id);
            if (icon) {
              ordered.push(icon);
              known.delete(id);
            }
          }
          for (const icon of state.desktop.icons) {
            if (known.has(icon.id)) ordered.push(icon);
          }
          return { desktop: { ...state.desktop, icons: ordered } };
        }),

      resetIconOrder: () =>
        set((state) => {
          const hidden = new Map(state.desktop.icons.map((i) => [i.id, i.hidden]));
          const icons = DEFAULT_ICONS.map((icon) => ({
            ...icon,
            hidden: hidden.get(icon.id) ?? false,
          }));
          return { desktop: { ...state.desktop, icons } };
        }),

      setShowIcons: (show) =>
        set((state) => ({ desktop: { ...state.desktop, showIcons: show } })),

      togglePinned: (id) =>
        set((state) => {
          const pinned = state.taskbar.pinned.includes(id);
          const nextPinned = pinned
            ? state.taskbar.pinned.filter((entry) => entry !== id)
            : [...state.taskbar.pinned, id];
          const nextOrder = pinned
            ? state.taskbar.order.filter((entry) => entry !== id)
            : [...state.taskbar.order.filter((entry) => entry !== id), id];
          return {
            taskbar: {
              ...state.taskbar,
              pinned: nextPinned,
              order: nextOrder,
            },
          };
        }),

      setPinnedOrder: (ids) =>
        set((state) => ({
          taskbar: { ...state.taskbar, order: ids },
        })),

      setTheme: (theme) =>
        set((state) => ({ ui: { ...state.ui, theme } })),

      setMirroredWallpaper: (config) =>
        set((state) => {
          const same = (a: WallpaperConfig | undefined) =>
            JSON.stringify(a) === JSON.stringify(config);
          if (same(state.desktop.wallpaper) && same(state.ui.wallpaper)) {
            return state;
          }
          return {
            desktop: { ...state.desktop, wallpaper: config },
            ui: { ...state.ui, wallpaper: config },
          };
        }),

      resetLayout: () =>
        set((state) => ({
          desktop: {
            ...state.desktop,
            icons: DEFAULT_ICONS,
            showIcons: true,
          },
          taskbar: { ...DEFAULT_PERSISTED.taskbar },
          windows: [],
          activeKey: null,
          openModes: {},
          widgetOrder: [...DEFAULT_WIDGET_ORDER],
          propertiesApp: null,
        })),
    }),
    {
      name: SHELL_STORAGE_KEY,
      version: PERSIST_VERSION,
      partialize: (state): PersistedState => ({
        version: PERSIST_VERSION,
        desktop: state.desktop,
        taskbar: state.taskbar,
        windows: state.windows,
        ui: state.ui,
      }),
      // Only the v2 schema is understood; older shell layout state is dropped
      // instead of being guessed at.
      migrate: (persisted, version) => {
        if (version === PERSIST_VERSION && persisted) {
          return persisted as PersistedState;
        }
        return DEFAULT_PERSISTED;
      },
      merge: (persisted, current) => {
        const stored = persisted as Partial<PersistedState> | undefined;
        // The old shell-owned "dashboard" (概览) app was replaced by the
        // standalone resource monitor ("monitor"). Map stored references so
        // existing layouts keep working; drop entries we no longer know.
        const migrateId = (id: string): string => (id === "dashboard" ? "monitor" : id);
        const validKey = (id: string): id is ModuleKey =>
          (MODULE_KEYS as readonly string[]).includes(id);
        const migrateIds = (ids: string[] | undefined, fallback: string[]): string[] => {
          const source = (ids ?? fallback).map(migrateId);
          return Array.from(new Set(source.filter(validKey)));
        };
        const seenWindows = new Set<string>();
        const windows = (stored?.windows ?? current.windows)
          .map((win) => ({ ...win, key: migrateId(win.key) }))
          .filter((win): win is WindowState => {
            if (!validKey(win.key) || seenWindows.has(win.key)) return false;
            seenWindows.add(win.key);
            return true;
          });
        const icons = (stored?.desktop?.icons ?? current.desktop.icons).map((icon) => {
          const id = migrateId(icon.id);
          return { ...icon, id };
        });
        // Apps added after this layout was stored (the standalone resource
        // monitor, quick start) get a visible desktop icon.
        for (const key of MODULE_KEYS) {
          if (!icons.some((icon) => icon.id === key)) {
            icons.push({ id: key, hidden: false });
          }
        }
        return {
          ...current,
          desktop: {
            ...current.desktop,
            ...(stored?.desktop ?? {}),
            icons,
          },
          taskbar: {
            ...current.taskbar,
            ...(stored?.taskbar ?? {}),
            pinned: migrateIds(stored?.taskbar?.pinned, current.taskbar.pinned),
            order: migrateIds(stored?.taskbar?.order, current.taskbar.order),
          },
          windows,
          ui: { ...current.ui, ...(stored?.ui ?? {}) },
        };
      },
    },
  ),
);
