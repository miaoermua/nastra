import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { apiErrorText, useApiClient } from "@nastra/api";
import { Badge, Button, Switch, toast, type BadgeTone } from "@nastra/ui";
import type { SharePlan, ShareProtocol, ShareStatusKind } from "../types";
import { Loading, Section, Unavailable } from "../ui";

const STATUS_TONES: Record<ShareStatusKind, BadgeTone> = {
  enabled: "success",
  disabled: "muted",
  unmanaged: "warning",
};

/** One protocol row: label, status badge, unit name and the switch. */
function ProtocolRow({
  protocol,
  disabled,
  onToggle,
}: {
  protocol: ShareProtocol;
  disabled: boolean;
  onToggle: (id: string, next: boolean) => void;
}) {
  const { t } = useTranslation();
  const enabled = protocol.status === "enabled";
  const label = t(`settings.shares.${protocol.protocol}`);
  return (
    <div className="flex flex-wrap items-center gap-2 border-t border-zinc-100 py-2 text-xs first:border-t-0 dark:border-zinc-800">
      <span className="w-12 font-medium">{label}</span>
      <Badge tone={STATUS_TONES[protocol.status]}>
        {t(`settings.shares.status.${protocol.status}`)}
      </Badge>
      {protocol.service && (
        <span className="font-mono text-[10px] text-zinc-400">{protocol.service}</span>
      )}
      <span className="flex-1" />
      <Switch
        checked={enabled}
        disabled={disabled || protocol.status === "unmanaged"}
        label={t("settings.shares.toggle", { protocol: label })}
        onChange={(next) => onToggle(protocol.protocol, next)}
      />
    </div>
  );
}

/** Confirmation block listing the plan steps before anything runs. */
function PlanConfirm({
  protocol,
  plan,
  busy,
  onConfirm,
  onCancel,
}: {
  protocol: string;
  plan: SharePlan;
  busy: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="my-2 space-y-2 rounded-md border border-zinc-200 p-2.5 text-xs dark:border-zinc-700">
      <p className="font-medium">{plan.impact}</p>
      <ul className="list-inside list-disc space-y-0.5 text-zinc-500">
        {plan.steps.map((step, index) => (
          <li key={index}>{step.description}</li>
        ))}
      </ul>
      <div className="flex items-center gap-2">
        <Button size="sm" disabled={busy} onClick={onConfirm}>
          {t("settings.shares.confirm")}
        </Button>
        <Button size="sm" variant="ghost" disabled={busy} onClick={onCancel}>
          {t("settings.common.cancel")}
        </Button>
        <span className="flex-1" />
        <span className="font-mono text-[10px] text-zinc-400">
          {t("settings.shares.planFor", { protocol: t(`settings.shares.${protocol}`) })}
        </span>
      </div>
    </div>
  );
}

/** 共享: SMB/NFS protocol switches managed through systemd (plan → apply). */
export default function SharesPage() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  // The plan awaiting confirmation: which protocol and what the server returned.
  const [pending, setPending] = useState<{ protocol: string; plan: SharePlan } | null>(null);

  const query = useQuery({
    queryKey: ["shares"],
    queryFn: ({ signal }) =>
      api.get<{ protocols: ShareProtocol[] }>("/api/v1/shares", undefined, signal),
  });

  const plan = useMutation({
    mutationFn: ({ protocol, enabled }: { protocol: string; enabled: boolean }) =>
      api.post<SharePlan>(`/api/v1/shares/${protocol}/plan`, { enabled }),
    onSuccess: (data, variables) => setPending({ protocol: variables.protocol, plan: data }),
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const apply = useMutation({
    mutationFn: (planId: string) =>
      api.post<{ ok: boolean }>(`/api/v1/shares/${pending?.protocol ?? ""}/apply`, {
        plan_id: planId,
      }),
    onSuccess: () => {
      setPending(null);
      toast.success(t("toast.success"));
      void queryClient.invalidateQueries({ queryKey: ["shares"] });
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const busy = plan.isPending || apply.isPending;

  function cancel() {
    setPending(null);
    plan.reset();
    apply.reset();
  }

  return (
    <>
      <h2 className="text-sm font-semibold">{t("settings.shares.title")}</h2>
      <Section title={t("settings.shares.title")} description={t("settings.shares.description")}>
        {query.isPending && <Loading />}
        {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
        {query.data && (
          <div>
            {query.data.protocols.map((protocol) => (
              <ProtocolRow
                key={protocol.protocol}
                protocol={protocol}
                disabled={busy}
                onToggle={(id, next) => plan.mutate({ protocol: id, enabled: next })}
              />
            ))}
            {query.data.protocols
              .filter((protocol) => protocol.status === "unmanaged")
              .map((protocol) => (
                <p
                  key={protocol.protocol}
                  className="mt-1 text-[10px] text-zinc-400"
                >
                  {t("settings.shares.unmanagedHint", {
                    protocol: t(`settings.shares.${protocol.protocol}`),
                    packages: (protocol.packages ?? []).join(", "),
                  })}
                </p>
              ))}
          </div>
        )}

        {pending && (
          <PlanConfirm
            protocol={pending.protocol}
            plan={pending.plan}
            busy={busy}
            onConfirm={() => apply.mutate(pending.plan.plan_id)}
            onCancel={cancel}
          />
        )}
        {plan.error && (
          <p className="mt-2 text-xs text-zinc-500">
            {t("settings.shares.errorPlan")} — <Unavailable error={plan.error} />
          </p>
        )}
        {apply.error && (
          <p className="mt-2 text-xs text-zinc-500">
            {t("settings.shares.errorApply")} — <Unavailable error={apply.error} />
          </p>
        )}
      </Section>
    </>
  );
}
