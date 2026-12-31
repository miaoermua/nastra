import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useApiClient, type ModuleState, type ModuleSummary } from "@nastra/api";
import { Badge, Switch, type BadgeTone } from "@nastra/ui";
import { WIDGET_IDS, useWidgetsStore } from "../store";
import { Empty, Row, Section, Table, Unavailable } from "../ui";

const STATE_TONES: Record<ModuleState, BadgeTone> = {
  active: "success",
  external: "default",
  degraded: "warning",
  disabled: "muted",
  unavailable: "danger",
};

/** A module is on when the server reports it running (docs/api.md). */
export function moduleEnabled(module: ModuleSummary): boolean {
  return module.state === "active" || module.state === "degraded" || module.state === "external";
}

/** Per-widget switches; persisted to settings.widgets.enabled[]. */
function WidgetsPanel() {
  const { t } = useTranslation();
  const { enabledIds, toggle } = useWidgetsStore();

  return (
    <Section title={t("settings.apps.widgets")} description={t("settings.apps.widgetsHint")}>
      <ul className="space-y-1.5 text-xs">
        {WIDGET_IDS.map((id) => (
          <li key={id} className="flex items-center gap-2">
            <span className="flex-1">{t(`widgets.${id}`)}</span>
            <Switch
              checked={enabledIds.includes(id)}
              label={t("settings.apps.toggleWidget", { name: t(`widgets.${id}`) })}
              onChange={() => toggle(id)}
            />
          </li>
        ))}
      </ul>
    </Section>
  );
}

/** 应用: module switches, desktop shortcuts, widgets and external services. */
export default function AppsPage() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();

  const modulesQuery = useQuery({
    queryKey: ["modules"],
    queryFn: ({ signal }) => api.get<ModuleSummary[]>("/api/v1/modules", undefined, signal),
    retry: 0,
  });

  const toggleModule = useMutation({
    mutationFn: ({ id, enabled }: { id: string; enabled: boolean }) =>
      api.patch<ModuleSummary>(`/api/v1/modules/${id}`, { enabled }),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["modules"] }),
  });

  const modules = modulesQuery.data ?? [];
  const external = modules.filter((module) => module.state === "external");

  return (
    <>
      <h2 className="text-sm font-semibold">{t("settings.apps.title")}</h2>

      <Section title={t("settings.apps.modules")} description={t("settings.apps.modulesHint")}>
        {modulesQuery.isPending && (
          <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>
        )}
        {modulesQuery.isError && <Unavailable error={modulesQuery.error} />}
        {modulesQuery.data && modules.length === 0 && <Empty />}
        {modules.length > 0 && (
          <ul className="space-y-1.5 text-xs">
            {modules.map((module) => {
              const enabled = moduleEnabled(module);
              return (
                <li key={module.id} className="flex items-center gap-2">
                  <span className="min-w-0 flex-1 truncate">
                    {module.name.zh || module.id}
                    <span className="ml-1.5 font-mono text-[10px] text-zinc-400">
                      {module.version}
                    </span>
                  </span>
                  <Badge tone={STATE_TONES[module.state]}>{module.state}</Badge>
                  <Switch
                    checked={enabled}
                    disabled={toggleModule.isPending || module.state === "unavailable"}
                    label={t("settings.apps.toggleModule", {
                      name: module.name.zh || module.id,
                    })}
                    onChange={(next) => toggleModule.mutate({ id: module.id, enabled: next })}
                  />
                </li>
              );
            })}
          </ul>
        )}
      </Section>

      <WidgetsPanel />

      <Section title={t("settings.apps.external")} description={t("settings.apps.externalHint")}>
        {modulesQuery.isPending && (
          <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>
        )}
        {modulesQuery.data && external.length === 0 && <Empty />}
        {external.length > 0 && (
          <Table head={[t("settings.apps.col.service"), t("settings.apps.col.state")]}>
            {external.map((service) => (
              <Row key={service.id}>
                <td className="font-medium">{service.name.zh || service.id}</td>
                <td>
                  <Badge tone={STATE_TONES[service.state]}>{service.state}</Badge>
                </td>
              </Row>
            ))}
          </Table>
        )}
      </Section>
    </>
  );
}
