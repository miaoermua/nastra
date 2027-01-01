import { useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router-dom";
import { ArrowLeft } from "lucide-react";
import { useApiClient } from "@nastra/api";
import { Badge, Button, type BadgeTone } from "@nastra/ui";
import { FormatDialog } from "../format-dialog";
import { formatBytes } from "../format";
import type {
  Disk,
  DiskSmart,
  Filesystem,
  SmartDetail,
  SmartInfo,
  StorageArray,
  SyncRule,
} from "../types";
import { Empty, Loading, Row, Section, Table, Unavailable } from "../ui";

const SMART_TONES: Record<SmartInfo["health"], BadgeTone> = {
  passed: "success",
  failed: "danger",
  unknown: "muted",
};

function SmartDetailsButton({
  disk,
  onOpenSmart,
}: {
  disk: string;
  onOpenSmart: (disk: string) => void;
}) {
  const { t } = useTranslation();
  return (
    <Button size="sm" variant="ghost" onClick={() => onOpenSmart(disk)}>
      {t("settings.storage.viewDetails")}
    </Button>
  );
}

function DisksPanel({
  onOpenSmart,
  onFormat,
}: {
  onOpenSmart: (disk: string) => void;
  onFormat: (disk: Disk) => void;
}) {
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
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
      {query.data && disks.length === 0 && <Empty />}
      {disks.length > 0 && (
        <Table head={[
          t("settings.storage.col.device"),
          t("settings.storage.col.model"),
          t("settings.storage.col.size"),
          t("settings.storage.col.transport"),
          "",
        ]}>
          {disks.map((disk) => (
            <Row key={disk.id}>
              <td className="font-mono">{disk.path}</td>
              <td>{disk.model}</td>
              <td className="font-mono">{formatBytes(disk.size_bytes)}</td>
              <td className="text-zinc-500">{disk.transport ?? "—"}</td>
              <td className="text-right">
                <div className="flex justify-end gap-1">
                  <Button size="sm" variant="ghost" onClick={() => onFormat(disk)}>
                    {t("settings.storage.format.button")}
                  </Button>
                  <SmartDetailsButton disk={disk.id} onOpenSmart={onOpenSmart} />
                </div>
              </td>
            </Row>
          ))}
        </Table>
      )}
    </Section>
  );
}

function SmartPanel({
  disks,
  onOpenSmart,
}: {
  disks: Disk[] | undefined;
  onOpenSmart: (disk: string) => void;
}) {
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
          "",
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
              <td className="text-right">
                <SmartDetailsButton disk={disk.id} onOpenSmart={onOpenSmart} />
              </td>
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
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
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
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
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
      {query.isPending && <Loading />}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}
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

function InfoItem({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="min-w-0">
      <dt className="text-zinc-500">{label}</dt>
      <dd className="mt-0.5 break-words font-mono">{children}</dd>
    </div>
  );
}

/** Subpage: parsed SMART report for one disk (opened from disks/SMART tables
 * or from a disk-health notification link `/app/settings/storage?disk=<id>`). */
function SmartDetailPage({ disk, onBack }: { disk: string; onBack: () => void }) {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["storage", "smart", disk],
    queryFn: ({ signal }) =>
      api.get<DiskSmart>(
        `/api/v1/storage/disks/${encodeURIComponent(disk)}/smart`,
        undefined,
        signal,
      ),
  });
  const data = query.data;
  const smart: SmartDetail | undefined = data?.smart;
  const standby = smart?.power_state === "standby" || smart?.power_state === "sleep";
  const hasNvme =
    smart !== undefined &&
    [
      smart.critical_warning,
      smart.percentage_used,
      smart.available_spare,
      smart.available_spare_threshold,
      smart.media_errors,
      smart.unsafe_shutdowns,
    ].some((value) => value !== undefined);

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" variant="secondary" onClick={onBack}>
          <ArrowLeft size={14} strokeWidth={2} />
          {t("settings.storage.smartDetail.back")}
        </Button>
        <h2 className="text-sm font-semibold">
          {t("settings.storage.smartDetail.title", { disk })}
        </h2>
      </div>

      {query.isPending && (
        <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>
      )}
      {query.isError && <Unavailable error={query.error} onRetry={() => void query.refetch()} />}

      {data && smart && (
        <>
          <Section title={data.model || data.name} description={data.path}>
            <dl className="grid gap-x-6 gap-y-3 text-xs sm:grid-cols-2 lg:grid-cols-3">
              <InfoItem label={t("settings.storage.smartDetail.health")}>
                <Badge tone={SMART_TONES[smart.health]}>
                  {t(`settings.storage.health.${smart.health}`)}
                </Badge>
              </InfoItem>
              <InfoItem label={t("settings.storage.smartDetail.powerState")}>
                {t(`settings.storage.smartDetail.powerStates.${smart.power_state}`)}
              </InfoItem>
              <InfoItem label={t("settings.storage.smartDetail.temperature")}>
                {smart.temperature_c !== undefined ? `${smart.temperature_c} °C` : "—"}
              </InfoItem>
              <InfoItem label={t("settings.storage.smartDetail.powerOnHours")}>
                {smart.power_on_hours ?? "—"}
              </InfoItem>
              <InfoItem label={t("settings.storage.smartDetail.powerCycles")}>
                {smart.power_cycle_count ?? "—"}
              </InfoItem>
              <InfoItem label={t("settings.storage.smartDetail.capacity")}>
                {data.size_bytes > 0 ? formatBytes(data.size_bytes) : "—"}
              </InfoItem>
              <InfoItem label={t("settings.storage.smartDetail.serial")}>
                {smart.serial_number ?? "—"}
              </InfoItem>
              <InfoItem label={t("settings.storage.smartDetail.firmware")}>
                {smart.firmware_version ?? "—"}
              </InfoItem>
              <InfoItem label={t("settings.storage.smartDetail.rotation")}>
                {smart.rotation_rate_rpm ? `${smart.rotation_rate_rpm} RPM` : "—"}
              </InfoItem>
              <InfoItem label={t("settings.storage.smartDetail.formFactor")}>
                {smart.form_factor ?? "—"}
              </InfoItem>
              <InfoItem label={t("settings.storage.smartDetail.protocol")}>
                {smart.protocol ?? "—"}
              </InfoItem>
              <InfoItem label={t("settings.storage.smartDetail.smartSupport")}>
                {smart.smart_available === undefined
                  ? "—"
                  : smart.smart_available
                    ? smart.smart_enabled === false
                      ? `${t("settings.storage.smartDetail.yes")} / ${t("settings.storage.smartDetail.no")}`
                      : t("settings.storage.smartDetail.yes")
                    : t("settings.storage.smartDetail.no")}
              </InfoItem>
              {smart.error_log_count !== undefined && (
                <InfoItem label={t("settings.storage.smartDetail.errorLog")}>
                  {smart.error_log_count}
                </InfoItem>
              )}
            </dl>
          </Section>

          {smart.issues.length > 0 && (
            <Section title={t("settings.storage.smartDetail.issues")}>
              <ul className="space-y-1.5 text-xs">
                {smart.issues.map((issue, index) => (
                  <li key={`${issue.code}-${index}`} className="flex items-start gap-2">
                    <Badge tone={issue.severity === "error" ? "danger" : "warning"}>
                      {issue.severity}
                    </Badge>
                    <span className="min-w-0 break-words">
                      {issue.message}{" "}
                      <span className="font-mono text-zinc-500">({issue.code})</span>
                    </span>
                  </li>
                ))}
              </ul>
            </Section>
          )}

          {standby ? (
            <Section title={t("settings.storage.smartDetail.attributes")}>
              <p className="text-xs text-zinc-500">
                {t("settings.storage.smartDetail.standby")}
              </p>
            </Section>
          ) : (
            <>
              {smart.attributes.length > 0 && (
                <Section title={t("settings.storage.smartDetail.attributes")}>
                  <Table
                    head={[
                      t("settings.storage.smartDetail.attr.id"),
                      t("settings.storage.smartDetail.attr.name"),
                      t("settings.storage.smartDetail.attr.value"),
                      t("settings.storage.smartDetail.attr.worst"),
                      t("settings.storage.smartDetail.attr.threshold"),
                      t("settings.storage.smartDetail.attr.raw"),
                      t("settings.storage.smartDetail.attr.status"),
                    ]}
                  >
                    {smart.attributes.map((attr) => (
                      <Row key={attr.id}>
                        <td className="font-mono text-zinc-500">{attr.id}</td>
                        <td className="font-mono">{attr.name}</td>
                        <td className="font-mono">{attr.value}</td>
                        <td className="font-mono">{attr.worst}</td>
                        <td className="font-mono">{attr.threshold}</td>
                        <td className="font-mono">{attr.raw || attr.raw_value}</td>
                        <td>
                          {attr.when_failed ? (
                            <Badge
                              tone={
                                attr.when_failed.toUpperCase().includes("FAILING")
                                  ? "danger"
                                  : "warning"
                              }
                            >
                              {attr.when_failed}
                            </Badge>
                          ) : attr.prefailure ? (
                            <span className="text-zinc-500">{attr.prefailure ? "P" : ""}</span>
                          ) : (
                            "—"
                          )}
                        </td>
                      </Row>
                    ))}
                  </Table>
                </Section>
              )}

              {smart.self_tests.length > 0 && (
                <Section title={t("settings.storage.smartDetail.selfTests")}>
                  <Table
                    head={[
                      t("settings.storage.smartDetail.test.kind"),
                      t("settings.storage.smartDetail.test.status"),
                      t("settings.storage.smartDetail.test.passed"),
                      t("settings.storage.smartDetail.test.hours"),
                    ]}
                  >
                    {smart.self_tests.map((test, index) => (
                      <Row key={`${test.kind}-${index}`}>
                        <td>{test.kind || "—"}</td>
                        <td>{test.status || "—"}</td>
                        <td>
                          {test.passed === undefined ? (
                            "—"
                          ) : (
                            <Badge tone={test.passed ? "success" : "danger"}>
                              {t(
                                test.passed
                                  ? "settings.storage.smartDetail.passed"
                                  : "settings.storage.smartDetail.failed",
                              )}
                            </Badge>
                          )}
                        </td>
                        <td className="font-mono">{test.lifetime_hours ?? "—"}</td>
                      </Row>
                    ))}
                  </Table>
                </Section>
              )}

              {hasNvme && (
                <Section title={t("settings.storage.smartDetail.nvme")}>
                  <dl className="grid gap-x-6 gap-y-3 text-xs sm:grid-cols-2 lg:grid-cols-3">
                    <InfoItem label={t("settings.storage.smartDetail.nvmeFields.criticalWarning")}>
                      {smart.critical_warning !== undefined
                        ? `0x${smart.critical_warning.toString(16)}`
                        : "—"}
                    </InfoItem>
                    <InfoItem label={t("settings.storage.smartDetail.nvmeFields.percentageUsed")}>
                      {smart.percentage_used !== undefined
                        ? `${smart.percentage_used}%`
                        : "—"}
                    </InfoItem>
                    <InfoItem label={t("settings.storage.smartDetail.nvmeFields.availableSpare")}>
                      {smart.available_spare !== undefined
                        ? `${smart.available_spare}%`
                        : "—"}
                    </InfoItem>
                    <InfoItem label={t("settings.storage.smartDetail.nvmeFields.spareThreshold")}>
                      {smart.available_spare_threshold !== undefined
                        ? `${smart.available_spare_threshold}%`
                        : "—"}
                    </InfoItem>
                    <InfoItem label={t("settings.storage.smartDetail.nvmeFields.mediaErrors")}>
                      {smart.media_errors ?? "—"}
                    </InfoItem>
                    <InfoItem label={t("settings.storage.smartDetail.nvmeFields.unsafeShutdowns")}>
                      {smart.unsafe_shutdowns ?? "—"}
                    </InfoItem>
                  </dl>
                </Section>
              )}
            </>
          )}

          {smart.messages.length > 0 && (
            <Section title={t("settings.storage.smartDetail.messages")}>
              <ul className="space-y-1 font-mono text-[11px] text-zinc-500">
                {smart.messages.map((message, index) => (
                  <li key={index} className="break-words">
                    {message}
                  </li>
                ))}
              </ul>
            </Section>
          )}
        </>
      )}
    </div>
  );
}

/** 存储: disks, SMART, arrays, filesystems, sync rules. */
export default function StoragePage() {
  const { t } = useTranslation();
  const api = useApiClient();
  const [searchParams, setSearchParams] = useSearchParams();
  const selectedDisk = searchParams.get("disk");
  // The disk whose format dialog is open (destructive, admin-only).
  const [formatDisk, setFormatDisk] = useState<Disk | null>(null);
  // The SMART panel reuses the disk list so the two stay in sync.
  const disksQuery = useQuery({
    queryKey: ["storage", "disks"],
    queryFn: ({ signal }) =>
      api.get<{ disks: Disk[] }>("/api/v1/storage/disks", undefined, signal),
  });

  function openSmart(disk: string) {
    const next = new URLSearchParams(searchParams);
    next.set("disk", disk);
    setSearchParams(next);
  }

  function closeSmart() {
    const next = new URLSearchParams(searchParams);
    next.delete("disk");
    setSearchParams(next);
  }

  if (selectedDisk) {
    return <SmartDetailPage disk={selectedDisk} onBack={closeSmart} />;
  }

  return (
    <>
      <h2 className="text-sm font-semibold">{t("settings.storage.title")}</h2>
      <DisksPanel onOpenSmart={openSmart} onFormat={setFormatDisk} />
      <SmartPanel disks={disksQuery.data?.disks} onOpenSmart={openSmart} />
      <ArraysPanel />
      <FilesystemsPanel />
      <SyncRulesPanel />
      {formatDisk && (
        <FormatDialog disk={formatDisk} onClose={() => setFormatDisk(null)} />
      )}
    </>
  );
}
