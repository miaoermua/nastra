import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import { apiErrorText, useApiClient } from "@nastra/api";
import { Button, toast } from "@nastra/ui";
import { formatBytes } from "./format";
import type { Disk, FormatApplyResult, FormatPlan, FormatStatus } from "./types";
import { Loading, Unavailable } from "./ui";

/**
 * Format dialog for one disk (docs/api.md "格式化").
 *
 * Destructive and admin-only. The flow mirrors the backend plan → apply:
 * 1. `GET /api/v1/storage/format/status` tells whether this host can format
 *    and which filesystem types are supported.
 * 2. The user picks a type, optionally a label, and must type the device name
 *    (the backend's `confirm` token) before a plan can be created.
 * 3. `POST /plan` returns the steps and impact; `POST /apply` executes them
 *    as a job. Both resend the same payload, so a state change in between
 *    makes the plan stale and the server refuses.
 */
export function FormatDialog({ disk, onClose }: { disk: Disk; onClose: () => void }) {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  // The confirmation token is the device basename (backend confirmation_token).
  const deviceName = disk.path.split("/").pop() ?? disk.path;
  const [fstype, setFstype] = useState("");
  const [label, setLabel] = useState("");
  const [confirm, setConfirm] = useState("");
  // The plan awaiting confirmation: null until POST /plan succeeds.
  const [plan, setPlan] = useState<FormatPlan | null>(null);

  const status = useQuery({
    queryKey: ["storage", "format", "status"],
    queryFn: ({ signal }) =>
      api.get<FormatStatus>("/api/v1/storage/format/status", undefined, signal),
    retry: 0,
  });

  useEffect(() => {
    function onKey(event: KeyboardEvent): void {
      if (event.key === "Escape") onClose();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  // Default the filesystem to the first type the host supports.
  useEffect(() => {
    const first = status.data?.supported_types[0];
    if (!fstype && first) setFstype(first);
  }, [status.data, fstype]);

  const planMutation = useMutation({
    mutationFn: () =>
      api.post<FormatPlan>("/api/v1/storage/format/plan", {
        device: disk.path,
        fstype,
        label: label.trim() ? label.trim() : undefined,
        confirm,
      }),
    onSuccess: (data) => setPlan(data),
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const applyMutation = useMutation({
    mutationFn: () =>
      api.post<FormatApplyResult>("/api/v1/storage/format/apply", {
        plan_id: plan?.plan_id ?? "",
        device: disk.path,
        fstype,
        label: label.trim() ? label.trim() : undefined,
        confirm,
      }),
    onSuccess: () => {
      toast.success(t("settings.storage.format.done"));
      onClose();
      // Refresh the disks and filesystems tables after the format.
      void queryClient.invalidateQueries({ queryKey: ["storage"] });
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const busy = planMutation.isPending || applyMutation.isPending;
  const ready = status.data?.status === "ready";
  const confirmMatches = confirm === deviceName;

  return (
    <div
      className="nui-anim-fade fixed inset-0 z-50 flex items-center justify-center bg-black/40 p-4 backdrop-blur-sm"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={t("settings.storage.format.title", { device: disk.path })}
        onClick={(event) => event.stopPropagation()}
        className="nui-anim-sheet nui-glass-strong w-[26rem] max-w-full rounded-nui-xl border border-nui-border p-4 text-xs text-nui-text shadow-nui-floating"
      >
        <div className="mb-3 flex items-center gap-2">
          <h2 className="flex-1 truncate text-sm font-semibold">
            {t("settings.storage.format.title", { device: disk.path })}
          </h2>
          <button
            type="button"
            aria-label={t("settings.storage.format.close")}
            onClick={onClose}
            className="nui-interactive rounded-nui-sm p-1 text-nui-text-subtle hover:bg-[var(--nastra-color-surface-hover)] hover:text-nui-text"
          >
            <X size={14} strokeWidth={2} />
          </button>
        </div>

        <dl className="mb-3 grid grid-cols-2 gap-x-4 gap-y-1 text-[11px]">
          <dt className="text-zinc-500">{t("settings.storage.col.model")}</dt>
          <dd className="truncate">{disk.model || "—"}</dd>
          <dt className="text-zinc-500">{t("settings.storage.col.size")}</dt>
          <dd className="font-mono">{formatBytes(disk.size_bytes)}</dd>
          <dt className="text-zinc-500">{t("settings.storage.smartDetail.serial")}</dt>
          <dd className="truncate font-mono">{disk.serial ?? "—"}</dd>
        </dl>

        {status.isPending && <Loading />}
        {status.isError && (
          <Unavailable error={status.error} onRetry={() => void status.refetch()} />
        )}

        {status.data && !ready && (
          <p className="rounded-md border border-zinc-200 p-2.5 text-zinc-500 dark:border-zinc-700">
            {t("settings.storage.format.unmanaged", {
              reason: status.data.reason ?? "",
            })}
          </p>
        )}

        {ready && !plan && (
          <div className="space-y-2.5">
            <label className="block space-y-1">
              <span className="text-zinc-500">{t("settings.storage.format.fstype")}</span>
              <select
                value={fstype}
                disabled={busy}
                onChange={(event) => setFstype(event.target.value)}
                className="h-7 w-full rounded-nui-sm border border-nui-border bg-nui-surface-muted px-2 text-xs text-nui-text"
              >
                {(status.data?.supported_types ?? []).map((type) => (
                  <option key={type} value={type}>
                    {type}
                  </option>
                ))}
              </select>
            </label>

            <label className="block space-y-1">
              <span className="text-zinc-500">
                {t("settings.storage.format.label")}
              </span>
              <input
                value={label}
                disabled={busy}
                maxLength={32}
                placeholder={t("settings.storage.format.labelPlaceholder")}
                onChange={(event) => setLabel(event.target.value)}
                className="h-7 w-full rounded-nui-sm border border-nui-border bg-nui-surface-muted px-2 text-xs text-nui-text"
              />
            </label>

            <p className="rounded-md border border-[var(--nastra-color-danger)] bg-[var(--nastra-color-danger-soft)] p-2.5 text-[var(--nastra-color-danger)]">
              {t("settings.storage.format.warning", { device: disk.path })}
            </p>

            <label className="block space-y-1">
              <span className="text-zinc-500">
                {t("settings.storage.format.confirmHint", { device: deviceName })}
              </span>
              <input
                value={confirm}
                disabled={busy}
                placeholder={t("settings.storage.format.confirmPlaceholder")}
                onChange={(event) => setConfirm(event.target.value)}
                className="h-7 w-full rounded-nui-sm border border-nui-border bg-nui-surface-muted px-2 font-mono text-xs text-nui-text"
              />
            </label>

            <div className="flex items-center gap-2 pt-1">
              <Button
                size="sm"
                variant="danger"
                disabled={busy || !fstype || !confirmMatches}
                onClick={() => planMutation.mutate()}
              >
                {t("settings.storage.format.plan")}
              </Button>
              <Button size="sm" variant="ghost" disabled={busy} onClick={onClose}>
                {t("settings.common.cancel")}
              </Button>
            </div>
          </div>
        )}

        {ready && plan && (
          <div className="space-y-2.5">
            <p className="font-medium text-[var(--nastra-color-danger)]">{plan.impact}</p>
            <ul className="list-inside list-disc space-y-0.5 text-zinc-500">
              {plan.steps.map((step, index) => (
                <li key={index}>{step.description}</li>
              ))}
            </ul>
            <div className="flex items-center gap-2 pt-1">
              <Button
                size="sm"
                variant="danger"
                disabled={busy}
                onClick={() => applyMutation.mutate()}
              >
                {t("settings.storage.format.execute")}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => {
                  setPlan(null);
                  planMutation.reset();
                  applyMutation.reset();
                }}
              >
                {t("settings.storage.format.back")}
              </Button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}