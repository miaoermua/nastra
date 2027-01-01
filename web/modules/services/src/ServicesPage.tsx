import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  apiErrorDetail,
  apiErrorText,
  apiErrorTitle,
  useApiClient,
  type ServiceUnit,
  type UnitAction,
} from "@nastra/api";
import { Badge, Button, Card, CardBody, CardHeader, EmptyState, ErrorState, LoadingState, toast } from "@nastra/ui";

const ACTIONS: UnitAction[] = ["start", "stop", "restart", "enable", "disable"];

/** Buttons that only make sense for a given state; the server re-checks anyway. */
function actionDisabledFor(unit: ServiceUnit, action: UnitAction): boolean {
  if (unit.load_state !== "loaded") return action !== "start";
  switch (action) {
    case "start":
      return unit.active_state === "active";
    case "stop":
      return unit.active_state !== "active";
    case "enable":
      return unit.enabled;
    case "disable":
      return !unit.enabled;
    default:
      return false;
  }
}

function stateTone(unit: ServiceUnit): "success" | "danger" | "warning" | "muted" {
  if (unit.active_state === "active") return "success";
  if (unit.active_state === "failed") return "danger";
  if (unit.active_state === "activating" || unit.active_state === "deactivating") return "warning";
  return "muted";
}

/**
 * Service list plus unit actions. Service start/stop is a direct operation per
 * docs/api.md (plan/apply is only for dangerous storage/upgrade operations),
 * so the mutation posts to the action endpoint and refetches the list.
 */
export function ServicesPage() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();

  const unitsQuery = useQuery({
    queryKey: ["services", "units"],
    queryFn: ({ signal }) =>
      api.get<ServiceUnit[]>("/api/v1/modules/services/units", undefined, signal),
  });

  const actionMutation = useMutation({
    mutationFn: ({ name, action }: { name: string; action: UnitAction }) =>
      api.post<unknown>(`/api/v1/modules/services/units/${encodeURIComponent(name)}/${action}`),
    onSuccess: () => {
      toast.success(t("toast.success"));
      void queryClient.invalidateQueries({ queryKey: ["services", "units"] });
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const units = unitsQuery.data ?? [];

  return (
    <Card className="flex h-full flex-col">
      <CardHeader>
        <h2 className="text-sm font-semibold">{t("services.title")}</h2>
        <span className="text-xs text-zinc-500">
          {unitsQuery.isPending ? t("services.loading") : t("services.count", { count: units.length })}
        </span>
      </CardHeader>
      <CardBody className="flex-1 overflow-auto">
        {unitsQuery.isError && (
          <div className="mb-3">
            <ErrorState
              title={apiErrorTitle(unitsQuery.error, t)}
              detail={apiErrorDetail(unitsQuery.error)}
              onRetry={() => void unitsQuery.refetch()}
            />
          </div>
        )}
        {actionMutation.isError && (
          <div className="mb-3">
            <ErrorState
              title={apiErrorTitle(actionMutation.error, t)}
              detail={apiErrorDetail(actionMutation.error)}
            />
          </div>
        )}
        {unitsQuery.isPending && (
          <div className="p-2">
            <LoadingState />
          </div>
        )}
        {unitsQuery.isSuccess && units.length === 0 && (
          <div className="p-2">
            <EmptyState />
          </div>
        )}
        <table className="w-full text-left text-sm">
          <thead className="text-xs text-zinc-500">
            <tr>
              <th className="py-1.5 pr-3 font-medium">{t("services.col.name")}</th>
              <th className="py-1.5 pr-3 font-medium">{t("services.col.state")}</th>
              <th className="py-1.5 pr-3 font-medium">{t("services.col.enabled")}</th>
              <th className="py-1.5 font-medium">{t("services.col.actions")}</th>
            </tr>
          </thead>
          <tbody>
            {units.map((unit) => (
              <tr key={unit.name} className="border-t border-zinc-100 dark:border-zinc-800">
                <td className="py-2 pr-3">
                  <div className="font-mono text-xs">{unit.name}</div>
                  {unit.description && (
                    <div className="text-xs text-zinc-500">{unit.description}</div>
                  )}
                </td>
                <td className="py-2 pr-3">
                  <Badge tone={stateTone(unit)}>{unit.active_state}</Badge>
                </td>
                <td className="py-2 pr-3">
                  <Badge tone={unit.enabled ? "success" : "muted"}>
                    {unit.enabled ? t("services.enabled") : t("services.disabledLabel")}
                  </Badge>
                </td>
                <td className="py-2">
                  <div className="flex flex-wrap gap-1">
                    {ACTIONS.map((action) => (
                      <Button
                        key={action}
                        size="sm"
                        variant={action === "stop" || action === "disable" ? "secondary" : "ghost"}
                        disabled={
                          actionDisabledFor(unit, action) || actionMutation.isPending
                        }
                        onClick={() =>
                          actionMutation.mutate({ name: unit.name, action })
                        }
                      >
                        {t(`services.action.${action}`)}
                      </Button>
                    ))}
                  </div>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        {unitsQuery.isPending && (
          <p className="py-4 text-center text-sm text-zinc-500">{t("services.loading")}</p>
        )}
      </CardBody>
    </Card>
  );
}