import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useApiClient } from "@nastra/api";
import { Badge, type BadgeTone } from "@nastra/ui";
import { formatBytes } from "../format";
import type {
  Disk,
  Filesystem,
  SmartInfo,
  StorageArray,
  SyncRule,
} from "../types";
import { Empty, Row, Section, Table, Unavailable } from "../ui";

const SMART_TONES: Record<SmartInfo["health"], BadgeTone> = {
  passed: "success",
  failed: "danger",
  unknown: "muted",
};

function DisksPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["storage", "disks"],
    queryFn: ({ signal }) =>
      api.get<{ disks: Disk[] }>("/api/v1/storage/disks", undefined, signal),
  });
  const disks = query.data?.disks ?? [];

  return (
    <Section title={t("settings.storage.disks")}>
      {query.isPending && <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>}
      {query.isError && <Unavailable error={query.error} />}
      {query.data && disks.length === 0 && <Empty />}
      {disks.length > 0 && (
        <Table head={[
          t("settings.storage.col.device"),
          t("settings.storage.col.model"),
          t("settings.storage.col.size"),
          t("settings.storage.col.transport"),
        ]}>
          {disks.map((disk) => (
            <Row key={disk.id}>
              <td className="font-mono">{disk.path}</td>
              <td>{disk.model}</td>
              <td className="font-mono">{formatBytes(disk.size_bytes)}</td>
              <td className="text-zinc-500">{disk.transport ?? "—"}</td>
            </Row>
          ))}
        </Table>
      )}
    </Section>
  );
}

function SmartPanel({ disks }: { disks: Disk[] | undefined }) {
  const { t } = useTranslation();
  return (
    <Section title={t("settings.storage.smart")} description={t("settings.storage.smartHint")}>
      {!disks && <Empty />}
      {disks && disks.length === 0 && <Empty />}
      {disks && disks.length > 0 && (
        <Table head={[
          t("settings.storage.col.device"),
          t("settings.storage.col.health"),
          t("settings.storage.col.temperature"),
          t("settings.storage.col.powerOnHours"),
        ]}>
          {disks.map((disk) => (
            <Row key={disk.id}>
              <td className="font-mono">{disk.path}</td>
              <td>
                <Badge tone={SMART_TONES[disk.smart.health]}>
                  {t(`settings.storage.health.${disk.smart.health}`)}
                </Badge>
              </td>
              <td className="font-mono">
                {disk.smart.temperature_c !== undefined ? `${disk.smart.temperature_c} °C` : "—"}
              </td>
              <td className="font-mono">{disk.smart.power_on_hours ?? "—"}</td>
            </Row>
          ))}
        </Table>
      )}
    </Section>
  );
}

function ArraysPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["storage", "arrays"],
    queryFn: ({ signal }) =>
      api.get<{ arrays: StorageArray[] }>("/api/v1/storage/arrays", undefined, signal),
  });
  const arrays = query.data?.arrays ?? [];

  return (
    <Section title={t("settings.storage.arrays")}>
      {query.isPending && <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>}
      {query.isError && <Unavailable error={query.error} />}
      {query.data && arrays.length === 0 && <Empty />}
      {arrays.length > 0 && (
        <Table head={[
          t("settings.storage.col.name"),
          t("settings.storage.col.kind"),
          t("settings.storage.col.level"),
          t("settings.storage.col.state"),
          t("settings.storage.col.members"),
          t("settings.storage.col.size"),
        ]}>
          {arrays.map((array) => (
            <Row key={array.id}>
              <td className="font-medium">{array.name}</td>
              <td className="font-mono">{array.kind}</td>
              <td className="font-mono">{array.level ?? "—"}</td>
              <td>{array.state}</td>
              <td className="font-mono text-zinc-500">{array.members.join(", ")}</td>
              <td className="font-mono">{formatBytes(array.size_bytes)}</td>
            </Row>
          ))}
        </Table>
      )}
    </Section>
  );
}

function FilesystemsPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["storage", "filesystems"],
    queryFn: ({ signal }) =>
      api.get<{ filesystems: Filesystem[] }>("/api/v1/storage/filesystems", undefined, signal),
  });
  const filesystems = query.data?.filesystems ?? [];

  return (
    <Section title={t("settings.storage.filesystems")}>
      {query.isPending && <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>}
      {query.isError && <Unavailable error={query.error} />}
      {query.data && filesystems.length === 0 && <Empty />}
      {filesystems.length > 0 && (
        <Table head={[
          t("settings.storage.col.mountpoint"),
          t("settings.storage.col.device"),
          t("settings.storage.col.fstype"),
          t("settings.storage.col.usage"),
          t("settings.storage.col.state"),
        ]}>
          {filesystems.map((fs) => (
            <Row key={`${fs.device}:${fs.mountpoint}`}>
              <td className="font-mono">{fs.mountpoint}</td>
              <td className="font-mono">{fs.device}</td>
              <td className="font-mono">{fs.fstype}</td>
              <td className="font-mono">
                {formatBytes(fs.used_bytes)} / {formatBytes(fs.size_bytes)}
              </td>
              <td>
                <Badge tone={fs.mounted ? "success" : "muted"}>
                  {fs.mounted
                    ? t("settings.storage.mounted")
                    : t("settings.storage.unmounted")}
                </Badge>
              </td>
            </Row>
          ))}
        </Table>
      )}
    </Section>
  );
}

function SyncRulesPanel() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["sync", "rules"],
    queryFn: ({ signal }) =>
      api.get<{ rules: SyncRule[] }>("/api/v1/modules/sync/rules", undefined, signal),
  });
  const rules = query.data?.rules ?? [];

  return (
    <Section title={t("settings.storage.syncRules")} description={t("settings.storage.syncHint")}>
      {query.isPending && <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>}
      {query.isError && <Unavailable error={query.error} />}
      {query.data && rules.length === 0 && <Empty />}
      {rules.length > 0 && (
        <Table head={[
          t("settings.storage.col.name"),
          t("settings.storage.col.source"),
          t("settings.storage.col.target"),
          t("settings.storage.col.lastResult"),
        ]}>
          {rules.map((rule) => (
            <Row key={rule.id}>
              <td className="font-medium">{rule.name}</td>
              <td className="font-mono">{rule.source}</td>
              <td className="font-mono">
                {rule.target.kind === "remote"
                  ? `${rule.target.host ?? ""}:${rule.target.path ?? ""}`
                  : rule.target.path ?? "—"}
              </td>
              <td>{rule.last_result ?? "—"}</td>
            </Row>
          ))}
        </Table>
      )}
    </Section>
  );
}

/** 存储: disks, SMART, arrays, filesystems, sync rules. */
export default function StoragePage() {
  const { t } = useTranslation();
  const api = useApiClient();
  // The SMART panel reuses the disk list so the two stay in sync.
  const disksQuery = useQuery({
    queryKey: ["storage", "disks"],
    queryFn: ({ signal }) =>
      api.get<{ disks: Disk[] }>("/api/v1/storage/disks", undefined, signal),
  });

  return (
    <>
      <h2 className="text-sm font-semibold">{t("settings.storage.title")}</h2>
      <DisksPanel />
      <SmartPanel disks={disksQuery.data?.disks} />
      <ArraysPanel />
      <FilesystemsPanel />
      <SyncRulesPanel />
    </>
  );
}
