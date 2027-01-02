import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { apiErrorText, useApiClient } from "@nastra/api";
import { Badge, Button, Switch, cn, toast, type BadgeTone } from "@nastra/ui";
import type {
  CpuPowerInfo,
  CpuPowerUpdate,
  DiskPowerState,
  DiskSleepPolicy,
  PowerPlan,
  PowerProfileKey,
  PowerProfileResponse,
  PowerStatus,
} from "../types";
import { Empty, Loading, Row, Section, Table, Unavailable } from "../ui";

/**
 * 电源管理（docs/api.md「电源管理与 SMART」）: power profiles, full CPU
 * frequency controls, disk sleep policy and safe reboot/shutdown. Network
 * settings live in their own section and are intentionally not here.
 */

const PROFILES: PowerProfileKey[] = ["performance", "balanced", "powersave"];
type PowerAction = "reboot" | "shutdown";

const INPUT_CLASS =
  "h-7 rounded-nui-sm border border-nui-border bg-nui-surface-muted px-2 text-xs text-nui-text outline-none";

const DISK_STATE_TONES: Record<DiskPowerState, BadgeTone> = {
  active: "success",
  standby: "muted",
  sleep: "muted",
  unknown: "warning",
};

/** kHz → whole MHz for display. */
function mhz(khz: number): string {
  return `${Math.round(khz / 1000)} MHz`;
}

/** The shared value when every entry agrees, otherwise null. */
function commonString(values: Array<string | null | undefined>): string | null {
  const present = values.filter((v): v is string => typeof v === "string" && v.length > 0);
  if (present.length !== values.length || present.length === 0) return null;
  const head = present[0];
  if (head === undefined) return null;
  return present.every((v) => v === head) ? head : null;
}

/* ── 电源模式（power profile） ─────────────────────────────────────────── */

function ProfilePanel({ cpu }: { cpu?: CpuPowerInfo }) {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey: ["power", "profile"],
    queryFn: ({ signal }) =>
      api.get<PowerProfileResponse>("/api/v1/system/power/profile", undefined, signal),
  });
  const mutation = useMutation({
    mutationFn: (profile: PowerProfileKey) =>
      api.request<PowerProfileResponse>("/api/v1/system/power/profile", {
        method: "PUT",
        body: { profile },
      }),
    onSuccess: (data) => {
      queryClient.setQueryData(["power", "profile"], data);
      if (data.cpupower) queryClient.setQueryData(["power", "cpupower"], data.cpupower);
      toast.success(
        t("settings.power.profile.applied", { label: t(`settings.power.profile.${data.profile}`) }),
      );
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const disabled = mutation.isPending || cpu?.available === false;

  return (
    <Section title={t("settings.power.profile.title")} description={t("settings.power.profile.description")}>
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {query.data && (
        <>
          <div className="grid gap-2 sm:grid-cols-3">
            {PROFILES.map((key) => {
              const active = query.data.profile === key;
              return (
                <button
                  key={key}
                  type="button"
                  aria-pressed={active}
                  disabled={disabled}
                  onClick={() => {
                    if (!active) mutation.mutate(key);
                  }}
                  className={cn(
                    "rounded-md border p-2.5 text-left text-xs transition-colors disabled:opacity-60",
                    active
                      ? "border-[var(--nastra-color-accent)] bg-[var(--nastra-color-accent-soft)]"
                      : "border-zinc-200 hover:bg-zinc-50 dark:border-zinc-800 dark:hover:bg-zinc-800",
                  )}
                >
                  <span className="flex items-center justify-between gap-2 font-medium">
                    {t(`settings.power.profile.${key}`)}
                    {active && <Badge tone="success">{t("settings.power.profile.current")}</Badge>}
                  </span>
                  <span className="mt-1 block text-zinc-500">
                    {t(`settings.power.profile.${key}Hint`)}
                  </span>
                </button>
              );
            })}
          </div>
          {cpu?.available === false && (
            <p className="mt-2 text-xs text-zinc-500">{t("settings.power.profile.unsupported")}</p>
          )}
        </>
      )}
    </Section>
  );
}

/* ── CPU 调频（cpupower） ──────────────────────────────────────────────── */

function CpuPowerPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey: ["power", "cpupower"],
    queryFn: ({ signal }) => api.get<CpuPowerInfo>("/api/v1/system/cpupower", undefined, signal),
  });
  const data = query.data;
  const policies = data?.policies ?? [];
  const first = policies[0];

  // undefined = untouched (derive from current data); string = user edit.
  const [governorEdit, setGovernorEdit] = useState<string | undefined>(undefined);
  const [minEdit, setMinEdit] = useState<string | undefined>(undefined);
  const [maxEdit, setMaxEdit] = useState<string | undefined>(undefined);
  const [eppEdit, setEppEdit] = useState<string | undefined>(undefined);

  function resetEdits() {
    setGovernorEdit(undefined);
    setMinEdit(undefined);
    setMaxEdit(undefined);
    setEppEdit(undefined);
  }

  const applyMutation = useMutation({
    mutationFn: (update: CpuPowerUpdate) =>
      api.request<CpuPowerInfo>("/api/v1/system/cpupower", { method: "PUT", body: update }),
    onSuccess: (info) => {
      queryClient.setQueryData(["power", "cpupower"], info);
      resetEdits();
      toast.success(t("settings.power.cpu.form.applied"));
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const boostMutation = useMutation({
    mutationFn: (boost: boolean) =>
      api.request<CpuPowerInfo>("/api/v1/system/cpupower", { method: "PUT", body: { boost } }),
    onSuccess: (info) => {
      queryClient.setQueryData(["power", "cpupower"], info);
      toast.success(t("settings.power.cpu.boostUpdated"));
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  if (query.isError) {
    return (
      <Section title={t("settings.power.cpu.title")} description={t("settings.power.cpu.description")}>
        <Unavailable error={query.error} onRetry={() => void query.refetch()} />
      </Section>
    );
  }
  if (!data) {
    return (
      <Section title={t("settings.power.cpu.title")} description={t("settings.power.cpu.description")}>
        <Loading />
      </Section>
    );
  }
  if (!data.available || !first) {
    return (
      <Section title={t("settings.power.cpu.title")} description={t("settings.power.cpu.description")}>
        <p className="text-xs text-zinc-500">{t("settings.power.cpu.unavailable")}</p>
      </Section>
    );
  }

  // Controls apply to every policy uniformly, so options are the intersection
  // of what each policy supports and the range must fit all of them.
  const currentGovernor = commonString(policies.map((p) => p.governor)) ?? "";
  const governorOptions = first.available_governors.filter((gov) =>
    policies.every((p) => p.available_governors.includes(gov)),
  );
  const governorChoices = Array.from(
    new Set([...(currentGovernor ? [currentGovernor] : []), ...governorOptions]),
  );
  const governorValue = governorEdit ?? currentGovernor;

  const minValue = minEdit ?? String(Math.round(first.min_freq_khz / 1000));
  const maxValue = maxEdit ?? String(Math.round(first.max_freq_khz / 1000));

  const eppPolicies = policies.filter((p) => p.available_epp && p.available_epp.length > 0);
  const eppSupported = eppPolicies.length > 0;
  const eppOptions =
    eppPolicies[0]?.available_epp?.filter((opt) =>
      eppPolicies.every((p) => p.available_epp?.includes(opt)),
    ) ?? [];
  const currentEpp = commonString(policies.map((p) => p.energy_performance_preference ?? null)) ?? "";
  const eppChoices = Array.from(new Set([...(currentEpp ? [currentEpp] : []), ...eppOptions]));
  const eppValue = eppEdit ?? "";

  const hwMin = Math.max(...policies.map((p) => p.hw_min_freq_khz));
  const hwMax = Math.min(...policies.map((p) => p.hw_max_freq_khz));

  function applyChanges() {
    const update: CpuPowerUpdate = {};
    if (governorValue) update.governor = governorValue;
    if (eppValue) update.energy_performance_preference = eppValue;

    const boundsError = () =>
      toast.error(
        t("settings.power.cpu.form.invalidFreq", { min: mhz(hwMin), max: mhz(hwMax) }),
      );

    let minKhz: number | undefined;
    if (minValue.trim() !== "") {
      const parsed = Math.round(Number(minValue) * 1000);
      if (!Number.isFinite(parsed) || parsed < hwMin || parsed > hwMax) {
        boundsError();
        return;
      }
      minKhz = parsed;
    }
    let maxKhz: number | undefined;
    if (maxValue.trim() !== "") {
      const parsed = Math.round(Number(maxValue) * 1000);
      if (!Number.isFinite(parsed) || parsed < hwMin || parsed > hwMax) {
        boundsError();
        return;
      }
      maxKhz = parsed;
    }
    if (minKhz !== undefined && maxKhz !== undefined && minKhz > maxKhz) {
      toast.error(t("settings.power.cpu.form.invalidRange"));
      return;
    }
    if (minKhz !== undefined) update.min_freq_khz = minKhz;
    if (maxKhz !== undefined) update.max_freq_khz = maxKhz;
    if (Object.keys(update).length === 0) {
      toast.error(t("settings.power.cpu.form.empty"));
      return;
    }
    applyMutation.mutate(update);
  }

  return (
    <Section title={t("settings.power.cpu.title")} description={t("settings.power.cpu.description")}>
      <div className="space-y-3">
        <div className="flex flex-wrap items-center gap-x-5 gap-y-2 text-xs text-zinc-500">
          <span>
            {t("settings.power.cpu.driver")}:{" "}
            <span className="font-mono">{data.scaling_driver ?? "—"}</span>
          </span>
          {data.boost !== undefined && (
            <span className="flex items-center gap-2">
              <span>{t("settings.power.cpu.boost")}</span>
              <Switch
                checked={data.boost}
                disabled={boostMutation.isPending}
                label={t("settings.power.cpu.boost")}
                onChange={(next) => boostMutation.mutate(next)}
              />
              <span>
                {data.boost ? t("settings.power.cpu.boostOn") : t("settings.power.cpu.boostOff")}
              </span>
            </span>
          )}
        </div>

        <Table
          head={[
            t("settings.power.cpu.col.policy"),
            t("settings.power.cpu.col.governor"),
            t("settings.power.cpu.col.current"),
            t("settings.power.cpu.col.range"),
            t("settings.power.cpu.col.epp"),
          ]}
        >
          {policies.map((policy) => (
            <Row key={policy.policy}>
              <td>
                <span className="font-mono">{policy.policy}</span>
                <span className="block font-mono text-[10px] text-zinc-400">
                  CPU {policy.cpus.join(", ")}
                </span>
              </td>
              <td className="whitespace-nowrap font-mono">{policy.governor}</td>
              <td className="whitespace-nowrap font-mono">{mhz(policy.current_freq_khz)}</td>
              <td className="whitespace-nowrap font-mono">
                {mhz(policy.min_freq_khz)} – {mhz(policy.max_freq_khz)}
              </td>
              <td className="whitespace-nowrap font-mono">
                {policy.energy_performance_preference ?? "—"}
              </td>
            </Row>
          ))}
        </Table>

        <div className="rounded-md border border-zinc-100 p-2.5 dark:border-zinc-800">
          <div className="flex flex-wrap items-baseline justify-between gap-2">
            <h4 className="text-xs font-medium">{t("settings.power.cpu.form.title")}</h4>
            <span className="text-[10px] text-zinc-400">
              {t("settings.power.cpu.form.rangeHint", { min: mhz(hwMin), max: mhz(hwMax) })}
            </span>
          </div>
          <p className="mt-0.5 text-[11px] text-zinc-500">{t("settings.power.cpu.form.hint")}</p>
          <div className="mt-2 grid gap-2 sm:grid-cols-2 lg:grid-cols-4">
            <label className="block space-y-1 text-xs">
              <span className="text-zinc-500">{t("settings.power.cpu.form.governor")}</span>
              <select
                className={cn(INPUT_CLASS, "w-full")}
                value={governorValue}
                disabled={applyMutation.isPending}
                onChange={(event) => setGovernorEdit(event.target.value)}
              >
                {governorValue === "" && (
                  <option value="">{t("settings.power.cpu.form.governorMixed")}</option>
                )}
                {governorChoices.map((gov) => (
                  <option key={gov} value={gov}>
                    {gov}
                  </option>
                ))}
              </select>
            </label>
            <label className="block space-y-1 text-xs">
              <span className="text-zinc-500">{t("settings.power.cpu.form.minFreq")}</span>
              <input
                type="number"
                className={cn(INPUT_CLASS, "w-full")}
                min={Math.round(hwMin / 1000)}
                max={Math.round(hwMax / 1000)}
                step={100}
                value={minValue}
                disabled={applyMutation.isPending}
                onChange={(event) => setMinEdit(event.target.value)}
              />
            </label>
            <label className="block space-y-1 text-xs">
              <span className="text-zinc-500">{t("settings.power.cpu.form.maxFreq")}</span>
              <input
                type="number"
                className={cn(INPUT_CLASS, "w-full")}
                min={Math.round(hwMin / 1000)}
                max={Math.round(hwMax / 1000)}
                step={100}
                value={maxValue}
                disabled={applyMutation.isPending}
                onChange={(event) => setMaxEdit(event.target.value)}
              />
            </label>
            {eppSupported && (
              <label className="block space-y-1 text-xs">
                <span className="text-zinc-500">{t("settings.power.cpu.form.epp")}</span>
                <select
                  className={cn(INPUT_CLASS, "w-full")}
                  value={eppValue}
                  disabled={applyMutation.isPending}
                  onChange={(event) => setEppEdit(event.target.value)}
                >
                  <option value="">{t("settings.power.cpu.form.keep")}</option>
                  {eppChoices.map((opt) => (
                    <option key={opt} value={opt}>
                      {opt}
                      {opt === currentEpp ? ` (${t("settings.power.profile.current")})` : ""}
                    </option>
                  ))}
                </select>
              </label>
            )}
          </div>
          <div className="mt-2 flex items-center gap-2">
            <Button size="sm" disabled={applyMutation.isPending} onClick={applyChanges}>
              {t("settings.power.cpu.form.apply")}
            </Button>
            {applyMutation.isPending && <Loading />}
          </div>
        </div>
      </div>
    </Section>
  );
}

/* ── 磁盘休眠策略 + 立即待机 ────────────────────────────────────────────── */

function DiskSleepPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey: ["power", "diskSleep"],
    queryFn: ({ signal }) => api.get<DiskSleepPolicy>("/api/v1/storage/sleep", undefined, signal),
  });
  const data = query.data;
  const [enabledEdit, setEnabledEdit] = useState<boolean | undefined>(undefined);
  const [minutesEdit, setMinutesEdit] = useState<string | undefined>(undefined);

  const enabled = enabledEdit ?? data?.enabled ?? false;
  const minutes = minutesEdit ?? (data ? String(data.idle_minutes) : "");

  const saveMutation = useMutation({
    mutationFn: (body: { enabled: boolean; idle_minutes: number }) =>
      api.request<DiskSleepPolicy>("/api/v1/storage/sleep", { method: "PUT", body }),
    onSuccess: (policy) => {
      queryClient.setQueryData(["power", "diskSleep"], policy);
      setEnabledEdit(undefined);
      setMinutesEdit(undefined);
      toast.success(t("settings.power.sleep.saved"));
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const standbyMutation = useMutation({
    mutationFn: (name: string) =>
      api.post<{ ok: boolean; name: string; state: string }>(
        `/api/v1/storage/disks/${encodeURIComponent(name)}/sleep`,
      ),
    onSuccess: (_result, name) => {
      toast.success(t("settings.power.sleep.standbySent", { disk: name }));
      void queryClient.invalidateQueries({ queryKey: ["power", "diskSleep"] });
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  function save() {
    const parsed = Number(minutes);
    if (!Number.isInteger(parsed) || parsed < 1 || parsed > 1440) {
      toast.error(t("settings.power.sleep.invalidMinutes"));
      return;
    }
    saveMutation.mutate({ enabled, idle_minutes: parsed });
  }

  return (
    <Section title={t("settings.power.sleep.title")} description={t("settings.power.sleep.description")}>
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {data && (
        <div className="space-y-3">
          <div className="flex flex-wrap items-center gap-3 text-xs">
            <span className="flex items-center gap-2">
              <Switch
                checked={enabled}
                disabled={saveMutation.isPending}
                label={t("settings.power.sleep.enabled")}
                onChange={(next) => setEnabledEdit(next)}
              />
              <span>{t("settings.power.sleep.enabled")}</span>
            </span>
            <label className="flex items-center gap-2 text-zinc-500">
              <span>{t("settings.power.sleep.idleMinutes")}</span>
              <input
                type="number"
                className={cn(INPUT_CLASS, "w-24")}
                min={1}
                max={1440}
                value={minutes}
                disabled={saveMutation.isPending}
                onChange={(event) => setMinutesEdit(event.target.value)}
              />
            </label>
            <Button size="sm" disabled={saveMutation.isPending} onClick={save}>
              {t("settings.power.sleep.save")}
            </Button>
          </div>

          {data.disks.length === 0 ? (
            <Empty />
          ) : (
            <Table
              head={[
                t("settings.power.sleep.col.disk"),
                t("settings.power.sleep.col.model"),
                t("settings.power.sleep.col.state"),
                t("settings.power.sleep.col.action"),
              ]}
            >
              {data.disks.map((disk) => (
                <Row key={disk.name}>
                  <td>
                    <span className="font-mono">{disk.name}</span>
                    <span className="block font-mono text-[10px] text-zinc-400">{disk.path}</span>
                  </td>
                  <td>{disk.model || "—"}</td>
                  <td>
                    <Badge tone={DISK_STATE_TONES[disk.state] ?? "muted"}>
                      {t(`settings.power.sleep.states.${disk.state}`, { defaultValue: disk.state })}
                    </Badge>
                  </td>
                  <td>
                    {disk.supported ? (
                      <Button
                        size="sm"
                        variant="secondary"
                        disabled={standbyMutation.isPending && standbyMutation.variables === disk.name}
                        onClick={() => standbyMutation.mutate(disk.name)}
                      >
                        {t("settings.power.sleep.standbyNow")}
                      </Button>
                    ) : (
                      <span className="text-zinc-400">{t("settings.power.sleep.unsupported")}</span>
                    )}
                  </td>
                </Row>
              ))}
            </Table>
          )}
        </div>
      )}
    </Section>
  );
}

/* ── 安全重启 / 关机（plan → apply） ───────────────────────────────────── */

function PowerActionPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["power", "status"],
    queryFn: ({ signal }) => api.get<PowerStatus>("/api/v1/power/status", undefined, signal),
  });
  const status = query.data;
  const [pending, setPending] = useState<{ kind: PowerAction; plan: PowerPlan } | null>(null);

  const planMutation = useMutation({
    mutationFn: (kind: PowerAction) => api.post<PowerPlan>(`/api/v1/power/${kind}/plan`),
    onSuccess: (plan, kind) => setPending({ kind, plan }),
    onError: (error) => toast.error(apiErrorText(error, t)),
  });
  const applyMutation = useMutation({
    mutationFn: ({ kind, planId }: { kind: PowerAction; planId: string }) =>
      api.post<unknown>(`/api/v1/power/${kind}/apply`, { plan_id: planId }),
    onSuccess: (_result, { kind }) => {
      toast.success(
        t(
          kind === "reboot"
            ? "settings.power.shutdown.rebootSent"
            : "settings.power.shutdown.shutdownSent",
        ),
      );
      setPending(null);
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const busy = planMutation.isPending || applyMutation.isPending;

  function actionLabel(kind: PowerAction): string {
    return t(
      kind === "reboot" ? "settings.power.shutdown.reboot" : "settings.power.shutdown.shutdown",
    );
  }

  function cancel() {
    setPending(null);
    planMutation.reset();
    applyMutation.reset();
  }

  const checklist = pending?.plan.checklist;
  const checklistRows: Array<[string, string[]]> = checklist
    ? [
        [t("settings.power.shutdown.syncTasks"), checklist.sync_tasks],
        [t("settings.power.shutdown.tempMounts"), checklist.temp_mounts],
        [t("settings.power.shutdown.shareClients"), checklist.share_clients],
        [t("settings.power.shutdown.pendingJobs"), checklist.pending_jobs],
        [t("settings.power.shutdown.loginSessions"), checklist.login_sessions],
      ]
    : [];

  return (
    <Section
      title={t("settings.power.shutdown.title")}
      description={t("settings.power.shutdown.description")}
    >
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {status && (
        <div className="space-y-2 text-xs">
          <div className="flex flex-wrap items-center gap-2">
            <Badge tone={status.status === "ready" ? "success" : "warning"}>
              {t(`settings.power.shutdown.status.${status.status}`, { defaultValue: status.status })}
            </Badge>
            {status.reboot_required && (
              <Badge tone="warning">{t("settings.power.shutdown.rebootRequired")}</Badge>
            )}
            {status.reason && (
              <span className="text-zinc-500">
                {t("settings.power.shutdown.reason")}: {status.reason}
              </span>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              size="sm"
              disabled={!status.reboot || busy}
              onClick={() => planMutation.mutate("reboot")}
            >
              {t("settings.power.shutdown.reboot")}
            </Button>
            <Button
              size="sm"
              variant="danger"
              disabled={!status.shutdown || busy}
              onClick={() => planMutation.mutate("shutdown")}
            >
              {t("settings.power.shutdown.shutdown")}
            </Button>
          </div>
        </div>
      )}

      {pending && checklist && (
        <div className="mt-3 space-y-2 rounded-md border border-zinc-200 p-2.5 text-xs dark:border-zinc-700">
          <p className="font-medium">
            {t("settings.power.shutdown.planTitle", { action: actionLabel(pending.kind) })}
          </p>
          <p className="text-zinc-500">{pending.plan.impact}</p>
          <div>
            <span className="text-zinc-500">{t("settings.power.shutdown.steps")}</span>
            <ol className="mt-1 list-inside list-decimal space-y-0.5">
              {pending.plan.steps.map((step, index) => (
                <li key={index}>{step.description}</li>
              ))}
            </ol>
          </div>
          <div>
            <span className="text-zinc-500">{t("settings.power.shutdown.checklist")}</span>
            <dl className="mt-1 grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5">
              {checklistRows.map(([label, items]) => (
                <div key={label} className="contents">
                  <dt className="text-zinc-500">{label}</dt>
                  <dd className="font-mono">
                    {items.length === 0 ? t("settings.power.shutdown.none") : items.join(", ")}
                  </dd>
                </div>
              ))}
            </dl>
          </div>
          <div className="flex items-center gap-2 pt-1">
            <Button
              size="sm"
              variant={pending.kind === "shutdown" ? "danger" : "default"}
              disabled={busy}
              onClick={() =>
                applyMutation.mutate({ kind: pending.kind, planId: pending.plan.plan_id })
              }
            >
              {pending.kind === "reboot"
                ? t("settings.power.shutdown.confirmReboot")
                : t("settings.power.shutdown.confirmShutdown")}
            </Button>
            <Button size="sm" variant="ghost" disabled={busy} onClick={cancel}>
              {t("settings.power.shutdown.cancel")}
            </Button>
          </div>
        </div>
      )}
    </Section>
  );
}

/** 电源管理: profiles, full CPU frequency controls, disk sleep, reboot/shutdown. */
export default function PowerPage() {
  const { t } = useTranslation();
  const api = useApiClient();
  // Shared with CpuPowerPanel (same query key) so profile buttons know whether
  // the host exposes cpufreq at all.
  const cpuQuery = useQuery({
    queryKey: ["power", "cpupower"],
    queryFn: ({ signal }) => api.get<CpuPowerInfo>("/api/v1/system/cpupower", undefined, signal),
  });

  return (
    <>
      <h2 className="text-sm font-semibold">{t("settings.power.title")}</h2>
      <ProfilePanel cpu={cpuQuery.data} />
      <CpuPowerPanel />
      <DiskSleepPanel />
      <PowerActionPanel />
    </>
  );
}
