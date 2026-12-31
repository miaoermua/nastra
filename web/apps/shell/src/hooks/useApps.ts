import { useQuery } from "@tanstack/react-query";
import { useApiClient, type ModuleSummary } from "@nastra/api";
import { MODULE_KEYS, type ModuleKey } from "../stores/persist";

/**
 * Apps stay on the desktop, taskbar and Launcher unless the user disabled
 * them; an `unavailable` module (host condition missing) still gets its icon
 * so its page can explain what is missing (docs/design.md "图标策略").
 */
export const HIDDEN_STATES = new Set(["disabled"]);

export interface AppsResult {
  /** Enabled built-in apps, in catalog order. */
  apps: ModuleKey[];
  /** Raw module list (undefined while loading or on failure). */
  modules: ModuleSummary[] | undefined;
  isPending: boolean;
  isError: boolean;
  refetch: () => void;
}

/**
 * Enabled apps for the desktop, taskbar and Launcher. Icons follow enabled
 * modules; with no backend reachable every built-in app is shown so the
 * desktop stays usable (docs/design.md fallback).
 */
export function useApps(): AppsResult {
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["modules"],
    queryFn: ({ signal }) => api.get<ModuleSummary[]>("/api/v1/modules", undefined, signal),
    retry: 0,
  });

  const modules = query.data;
  const apps: ModuleKey[] = modules
    ? MODULE_KEYS.filter((key) => {
        const entry = modules.find((m) => m.id === key);
        return entry === undefined || !HIDDEN_STATES.has(entry.state);
      })
    : MODULE_KEYS;

  return {
    apps,
    modules,
    isPending: query.isPending,
    isError: query.isError,
    refetch: () => void query.refetch(),
  };
}
