import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Download, Trash2 } from "lucide-react";
import { apiErrorText, useApiClient, type BackupEntry, type BackupSettings } from "@nastra/api";
import { Badge, Button, Switch, cn, toast, type BadgeTone } from "@nastra/ui";
import { formatBytes, formatTimestamp } from "../format";
import { Empty, Loading, Row, Section, Table, Unavailable } from "../ui";

const TIME_INPUT_CLASS =
  "h-7 rounded-nui-sm border border-nui-border bg-nui-surface-muted px-2 text-xs text-nui-text outline-none";

/** Badge tone per backup kind: routine backups vs. the safety nets. */
const KIND_TONES: Record<string, BadgeTone> = {
  daily: "default",
  manual: "default",
  "pre-migration": "warning",
  "pre-restore": "warning",
};

const QUERY_KEY = ["system", "backups"] as const;
const SETTINGS_KEY = ["system", "backup-settings"] as const;

/** 自动备份: the switch plus the local time the daily archive runs at. */
function AutoBackupPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const [time, setTime] = useState("");

  const query = useQuery({
    queryKey: SETTINGS_KEY,
    queryFn: ({ signal }) =>
      api.get<BackupSettings>("/api/v1/system/backup-settings", undefined, signal),
  });

  // Mirror the stored time into the input when it arrives or changes.
  useEffect(() => {
    if (query.data) setTime(query.data.time);
  }, [query.data]);

  const mutation = useMutation({
    mutationFn: (body: Partial<BackupSettings>) =>
      api.put<BackupSettings>("/api/v1/system/backup-settings", body),
    onSuccess: (settings) => {
      queryClient.setQueryData(SETTINGS_KEY, settings);
      toast.success(t("settings.system.saved"));
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const settings = query.data;
  // Only a complete `HH:MM` can be saved: an empty or partial input would be
  // rejected by the API anyway.
  const validTime = /^([01]\d|2[0-3]):[0-5]\d$/.test(time);
  const dirty = settings !== undefined && time !== settings.time && validTime;

  return (
    <Section title={t("settings.system.auto.title")} description={t("settings.system.auto.description")}>
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {settings && (
        <div className="space-y-3 text-xs">
          <div className="flex flex-wrap items-center gap-2">
            <Switch
              checked={settings.auto_enabled}
              disabled={mutation.isPending}
              label={t("settings.system.auto.enabled")}
              onChange={(next) => mutation.mutate({ auto_enabled: next })}
            />
            <span>{t("settings.system.auto.enabled")}</span>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <label className="text-zinc-500" htmlFor="backup-time">
              {t("settings.system.auto.time")}
            </label>
            <input
              id="backup-time"
              type="time"
              step={60}
              className={cn(TIME_INPUT_CLASS, "font-mono")}
              value={time}
              disabled={mutation.isPending}
              onChange={(event) => setTime(event.target.value)}
            />
            <Button
              size="sm"
              disabled={!dirty || mutation.isPending}
              onClick={() => mutation.mutate({ time })}
            >
              {mutation.isPending ? t("settings.common.saving") : t("settings.common.save")}
            </Button>
          </div>

          <p className="text-zinc-500">
            {settings.auto_enabled
              ? t("settings.system.auto.hint", { time: settings.time })
              : t("settings.system.auto.hintOff")}
          </p>
        </div>
      )}
    </Section>
  );
}

/** 备份列表: every managed archive, newest first, with download and delete. */
function BackupsPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);

  const query = useQuery({
    queryKey: QUERY_KEY,
    queryFn: ({ signal }) => api.get<BackupEntry[]>("/api/v1/system/backups", undefined, signal),
  });

  const createMutation = useMutation({
    mutationFn: () => api.post<BackupEntry>("/api/v1/system/backups"),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: QUERY_KEY });
      toast.success(t("settings.system.backups.created"));
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  const deleteMutation = useMutation({
    mutationFn: (name: string) =>
      api.delete<{ ok: boolean }>(`/api/v1/system/backups/${encodeURIComponent(name)}`),
    onSuccess: () => {
      setConfirmDelete(null);
      void queryClient.invalidateQueries({ queryKey: QUERY_KEY });
      toast.success(t("settings.system.backups.deleted"));
    },
    onError: (error) => toast.error(apiErrorText(error, t)),
  });

  async function download(entry: BackupEntry) {
    try {
      // Session auth lives in an HttpOnly cookie, so the download goes
      // through fetch + blob rather than a bare link.
      const response = await fetch(
        `${api.baseUrl}/api/v1/system/backups/${encodeURIComponent(entry.name)}/download`,
        { credentials: "include" },
      );
      if (!response.ok) throw new Error(String(response.status));
      const blob = await response.blob();
      const url = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = url;
      link.download = entry.name;
      document.body.appendChild(link);
      link.click();
      link.remove();
      URL.revokeObjectURL(url);
    } catch {
      toast.error(t("settings.system.backups.downloadFailed"));
    }
  }

  const pending = createMutation.isPending || deleteMutation.isPending;
  const backups = query.data ?? [];

  return (
    <Section
      title={t("settings.system.backups.title")}
      description={t("settings.system.backups.description")}
      actions={
        <Button
          size="sm"
          disabled={pending}
          onClick={() => createMutation.mutate()}
        >
          {createMutation.isPending
            ? t("settings.system.backups.creating")
            : t("settings.system.backups.create")}
        </Button>
      }
    >
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {query.data && backups.length === 0 && <Empty />}
      {backups.length > 0 && (
        <Table
          head={[
            t("settings.system.backups.col.name"),
            t("settings.system.backups.col.kind"),
            t("settings.system.backups.col.createdAt"),
            t("settings.system.backups.col.size"),
            t("settings.system.backups.col.actions"),
          ]}
        >
          {backups.map((entry) => (
            <Row key={entry.name}>
              <td className="align-top font-mono text-[11px] break-all">{entry.name}</td>
              <td className="align-top">
                <Badge tone={KIND_TONES[entry.kind] ?? "muted"}>
                  {t(`settings.system.kinds.${entry.kind}`, { defaultValue: entry.kind })}
                </Badge>
              </td>
              <td className="align-top font-mono">{formatTimestamp(entry.created_at)}</td>
              <td className="align-top font-mono">{formatBytes(entry.size)}</td>
              <td className="align-top">
                {confirmDelete === entry.name ? (
                  <span className="flex items-center gap-1.5">
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={pending}
                      onClick={() => deleteMutation.mutate(entry.name)}
                    >
                      {t("settings.system.backups.deleteConfirm")}
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={pending}
                      onClick={() => setConfirmDelete(null)}
                    >
                      {t("settings.common.cancel")}
                    </Button>
                  </span>
                ) : (
                  <span className="flex items-center gap-1.5">
                    <Button size="sm" variant="secondary" onClick={() => void download(entry)}>
                      <Download size={13} strokeWidth={2} className="mr-1" />
                      {t("settings.system.backups.download")}
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={pending}
                      onClick={() => setConfirmDelete(entry.name)}
                    >
                      <Trash2 size={13} strokeWidth={2} />
                    </Button>
                  </span>
                )}
              </td>
            </Row>
          ))}
        </Table>
      )}
    </Section>
  );
}

/** 系统: 备份管理 — auto-backup settings and the managed `.tar.zst` archives. */
export default function SystemPage() {
  const { t } = useTranslation();
  return (
    <>
      <h2 className="text-sm font-semibold">{t("settings.system.title")}</h2>
      <AutoBackupPanel />
      <BackupsPanel />
    </>
  );
}
