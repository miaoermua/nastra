import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import { apiErrorDetail, apiErrorTitle, useApiClient, type ModuleSummary } from "@nastra/api";
import { useQuery } from "@tanstack/react-query";
import { ErrorState } from "@nastra/ui";
import { useShellStore } from "../stores/useShellStore";
import { APP_CATEGORIES, MODULE_KEYS, type ModuleKey } from "../stores/persist";
import { AppIcon } from "./AppIcon";

/**
 * Small properties dialog shared by the taskbar item menu and the desktop
 * icon menu (docs/design.md "图标右键：打开、固定到任务栏/移除、属性").
 */
export function AppPropertiesDialog({ appId }: { appId: string }) {
  const { t } = useTranslation();
  const api = useApiClient();
  const closeProperties = useShellStore((state) => state.closeProperties);

  const query = useQuery({
    queryKey: ["modules"],
    queryFn: ({ signal }) => api.get<ModuleSummary[]>("/api/v1/modules", undefined, signal),
    retry: 0,
  });

  useEffect(() => {
    function onKey(event: KeyboardEvent): void {
      if (event.key === "Escape") closeProperties();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [closeProperties]);

  const module = query.data?.find((entry) => entry.id === appId);
  const known = (MODULE_KEYS as string[]).includes(appId);
  const label = known
    ? t(`nav.${appId}`)
    : module?.name.zh || module?.name.en || appId;
  const category = APP_CATEGORIES[appId as ModuleKey];

  const rows: Array<[string, string]> = [
    [t("properties.id"), appId],
    [t("properties.name"), label],
    [
      t("properties.category"),
      category
        ? t(`properties.categories.${category}`)
        : t("properties.shell"),
    ],
    [t("properties.state"), module ? module.state : t("properties.builtin")],
    [t("properties.version"), module?.version ?? "—"],
    [t("properties.provider"), module?.provider ?? "—"],
  ];

  return (
    <div
      className="nui-anim-fade fixed inset-0 z-50 flex items-center justify-center bg-black/40 p-4 backdrop-blur-sm"
      onClick={closeProperties}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={t("properties.title")}
        onClick={(event) => event.stopPropagation()}
        className="nui-anim-sheet nui-glass-strong w-80 max-w-full rounded-nui-xl border border-nui-border p-4 text-xs text-nui-text shadow-nui-floating"
      >
        <div className="mb-3 flex items-center gap-2.5">
          <AppIcon appId={appId} label={label} size={36} />
          <h2 className="flex-1 truncate text-sm font-semibold">{label}</h2>
          <button
            type="button"
            aria-label={t("properties.close")}
            onClick={closeProperties}
            className="nui-interactive rounded-nui-sm p-1 text-nui-text-subtle hover:bg-[var(--nastra-color-surface-hover)] hover:text-nui-text"
          >
            <X size={14} strokeWidth={2} />
          </button>
        </div>
        {query.isError && !query.data ? (
          <ErrorState
            compact
            title={apiErrorTitle(query.error, t)}
            detail={apiErrorDetail(query.error)}
            onRetry={() => void query.refetch()}
          />
        ) : (
          <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1.5">
            {rows.map(([key, value]) => (
              <div key={key} className="contents">
                <dt className="text-zinc-500">{key}</dt>
                <dd className="truncate text-right font-mono">{value}</dd>
              </div>
            ))}
          </dl>
        )}
      </div>
    </div>
  );
}
