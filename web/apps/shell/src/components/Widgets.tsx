import { useRef } from "react";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { Badge, Card, CardBody, CardHeader, type BadgeTone } from "@nastra/ui";
import { useApiClient, type ModuleState, type ModuleSummary, type SystemInfo } from "@nastra/api";
import { useWidgetsStore } from "@nastra/settings/store";
import { useWindowStore, type WidgetId } from "../store";

const STATE_TONES: Record<ModuleState, BadgeTone> = {
  active: "success",
  external: "default",
  degraded: "warning",
  disabled: "muted",
  unavailable: "danger",
};

function SystemWidget() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["system"],
    queryFn: ({ signal }) => api.get<SystemInfo>("/api/v1/system", undefined, signal),
    retry: 0,
  });

  return (
    <Card>
      <CardHeader>
        <h3 className="text-xs font-semibold">{t("widgets.system")}</h3>
      </CardHeader>
      <CardBody className="text-xs">
        {query.isPending && <p className="text-zinc-500">{t("widgets.loading")}</p>}
        {query.isError && <p className="text-zinc-500">{t("widgets.unavailable")}</p>}
        {query.data && (
          <dl className="space-y-1">
            <div className="flex justify-between gap-2">
              <dt className="text-zinc-500">{t("dashboard.hostname")}</dt>
              <dd className="truncate font-mono">{query.data.hostname}</dd>
            </div>
            <div className="flex justify-between gap-2">
              <dt className="text-zinc-500">{t("dashboard.distribution")}</dt>
              <dd className="truncate font-mono">{query.data.distro}</dd>
            </div>
            <div className="flex justify-between gap-2">
              <dt className="text-zinc-500">{t("dashboard.uptime")}</dt>
              <dd className="font-mono">
                {Math.floor(query.data.uptime_seconds / 86400)}d{" "}
                {Math.floor((query.data.uptime_seconds % 86400) / 3600)}h
              </dd>
            </div>
          </dl>
        )}
      </CardBody>
    </Card>
  );
}

function ModulesWidget() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["modules"],
    queryFn: ({ signal }) => api.get<ModuleSummary[]>("/api/v1/modules", undefined, signal),
    retry: 0,
  });

  return (
    <Card>
      <CardHeader>
        <h3 className="text-xs font-semibold">{t("widgets.modules")}</h3>
      </CardHeader>
      <CardBody className="text-xs">
        {query.isPending && <p className="text-zinc-500">{t("widgets.loading")}</p>}
        {query.isError && <p className="text-zinc-500">{t("widgets.unavailable")}</p>}
        {query.data && query.data.length === 0 && (
          <p className="text-zinc-500">{t("widgets.noModules")}</p>
        )}
        {query.data && query.data.length > 0 && (
          <ul className="space-y-1.5">
            {query.data.map((m) => (
              <li key={m.id} className="flex items-center justify-between gap-2">
                <span className="truncate text-zinc-600 dark:text-zinc-400">
                  {m.name.zh || m.id}
                </span>
                <Badge tone={STATE_TONES[m.state]}>{m.state}</Badge>
              </li>
            ))}
          </ul>
        )}
      </CardBody>
    </Card>
  );
}

/**
 * Read-only widget column on the desktop's right edge (docs/design.md):
 * fixed width, vertical stack, drag onto another widget to swap places.
 */
export function Widgets() {
  const { widgetOrder, moveWidget } = useWindowStore();
  const { enabledIds } = useWidgetsStore();
  const dragId = useRef<WidgetId | null>(null);

  // Only widgets toggled on in settings are rendered (docs/design.md).
  const visible = widgetOrder.filter((id) => enabledIds.includes(id));
  if (visible.length === 0) return null;

  function render(id: WidgetId) {
    return id === "system" ? <SystemWidget /> : <ModulesWidget />;
  }

  return (
    <aside className="hidden w-72 shrink-0 flex-col gap-3 overflow-auto border-l border-zinc-200 p-3 lg:flex dark:border-zinc-800">
      {visible.map((id) => (
        <div
          key={id}
          draggable
          onDragStart={() => {
            dragId.current = id;
          }}
          onDragOver={(event) => event.preventDefault()}
          onDrop={(event) => {
            event.preventDefault();
            if (dragId.current) moveWidget(dragId.current, id);
            dragId.current = null;
          }}
        >
          {render(id)}
        </div>
      ))}
    </aside>
  );
}