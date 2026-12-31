import { create } from "zustand";
import { persist } from "zustand/middleware";

/**
 * Client-side settings owned by the settings module and consumed by the
 * shell (docs/design.md "settings.*"). Persisted in localStorage under one key
 * shaped like the server-side namespace `settings.*`; once a settings API
 * lands this store is the only place that has to change.
 */
export const SETTINGS_STORAGE_KEY = "nastra.settings";

/** Widget ids shipped by the shell, in the order the settings list shows them. */
export const WIDGET_IDS = ["system", "modules"] as const;

export interface ClientSettings {
  /** settings.widgets.enabled[] — widget ids shown on the desktop. */
  widgets: { enabled: string[] };
  /** settings.desktop.customIcons[appId] = url */
  desktop: { customIcons: Record<string, string> };
}

export const DEFAULT_SETTINGS: ClientSettings = {
  widgets: { enabled: [...WIDGET_IDS] },
  desktop: { customIcons: {} },
};

interface SettingsStoreState extends ClientSettings {
  setWidgetEnabled: (id: string, enabled: boolean) => void;
  toggleWidget: (id: string) => void;
  setCustomIcon: (appId: string, url: string | null) => void;
}

export const useSettingsStore = create<SettingsStoreState>()(
  persist(
    (set) => ({
      ...DEFAULT_SETTINGS,

      setWidgetEnabled: (id, enabled) =>
        set((state) => {
          const rest = state.widgets.enabled.filter((entry) => entry !== id);
          return { widgets: { enabled: enabled ? [...rest, id] : rest } };
        }),

      toggleWidget: (id) =>
        set((state) => {
          const wasEnabled = state.widgets.enabled.includes(id);
          const rest = state.widgets.enabled.filter((entry) => entry !== id);
          return { widgets: { enabled: wasEnabled ? rest : [...rest, id] } };
        }),

      setCustomIcon: (appId, url) =>
        set((state) => {
          const customIcons = { ...state.desktop.customIcons };
          const trimmed = url?.trim() ?? "";
          if (trimmed) customIcons[appId] = trimmed;
          else delete customIcons[appId];
          return { desktop: { ...state.desktop, customIcons } };
        }),
    }),
    {
      name: SETTINGS_STORAGE_KEY,
      // Merge field by field so a stored blob missing a newer key still gets
      // the defaults, and the actions on the state are never overwritten.
      merge: (persisted, current) => {
        const stored = persisted as Partial<ClientSettings> | undefined;
        return {
          ...current,
          widgets: { enabled: stored?.widgets?.enabled ?? current.widgets.enabled },
          desktop: { customIcons: stored?.desktop?.customIcons ?? current.desktop.customIcons },
        };
      },
    },
  ),
);

/**
 * Widgets slice used by the shell: `enabledIds` (persisted) and `toggle`.
 * Backed by the settings store so the shell and the settings page agree.
 */
export function useWidgetsStore(): {
  enabledIds: string[];
  toggle: (id: string) => void;
} {
  const enabledIds = useSettingsStore((state) => state.widgets.enabled);
  const toggle = useSettingsStore((state) => state.toggleWidget);
  return { enabledIds, toggle };
}
