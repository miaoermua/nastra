import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  ArrowDown,
  ArrowUp,
  ChevronDown,
  ChevronRight,
  Cpu,
  Gauge,
  HardDrive,
  Layers,
  List,
  MemoryStick,
  Network,
  Search,
  Server,
  type LucideIcon,
} from "lucide-react";
import {
  Badge,
  Button,
  Card,
  CardBody,
  CardHeader,
  ErrorState,
  LoadingState,
  SidebarNav,
  navItemClass,
  type BadgeTone,
} from "@nastra/ui";
import {
  apiErrorDetail,
  apiErrorTitle,
  errorInfoTitle,
  useApiClient,
  type Job,
  type JobStatus,
  type ResourceProcess,
  type SystemInfo,
} from "@nastra/api";
import { useResourceFeed } from "../hooks/useResourceFeed";
import { useResourcesStore, useWindowStore, type ResourceSample, type ResourceTab } from "../store";
import { AppIcon } from "./AppIcon";

const STATUS_TONES: Record<JobStatus, BadgeTone> = {
  queued: "muted",
  running: "warning",
  succeeded: "success",
  failed: "danger",
  cancelled: "muted",
};

// Placeholder jobs until a job-list endpoint exists (docs/design.md).
// Keep the prop-driven shape: swap this for a query when the backend lands.
const PLACEHOLDER_JOBS: Job[] = [
  {
    id: "01JEXAMPLE0000000000000001",
    status: "running",
    action: "system.upgrade",
    target: "host",
    created_at: 0,
  },
  {
    id: "01JEXAMPLE0000000000000002",
    status: "succeeded",
    action: "modules.sync",
    target: "files",
    created_at: 0,
    finished_at: 0,
  },
];

export type ProcessSortKey = "cpu" | "memory" | "pid" | "name";

export interface ProcessNode {
  process: ResourceProcess;
  children: ProcessNode[];
}

function compareProcesses(a: ResourceProcess, b: ResourceProcess, key: ProcessSortKey): number {
  switch (key) {
    case "cpu":
      return b.cpu_percent - a.cpu_percent || a.pid - b.pid;
    case "memory":
      return b.memory_bytes - a.memory_bytes || a.pid - b.pid;
    case "pid":
      return a.pid - b.pid;
    case "name":
      return a.name.localeCompare(b.name) || a.pid - b.pid;
  }
}

/**
 * Build the process tree from the flat snapshot (`ppid` links) and sort every
 * sibling list by the active key. Processes whose parent is not in the
 * snapshot (kernel threads, or a parent that exited between samples) become
 * roots so nothing is dropped.
 */
export function buildProcessTree(processes: ResourceProcess[], sortKey: ProcessSortKey): ProcessNode[] {
  const nodes = new Map<number, ProcessNode>();
  for (const proc of processes) {
    nodes.set(proc.pid, { process: proc, children: [] });
  }
  const roots: ProcessNode[] = [];
  for (const node of nodes.values()) {
    const parent = node.process.ppid === node.process.pid ? undefined : nodes.get(node.process.ppid);
    if (parent) parent.children.push(node);
    else roots.push(node);
  }
  const sortLevel = (level: ProcessNode[]): void => {
    level.sort((a, b) => compareProcesses(a.process, b.process, sortKey));
    for (const node of level) sortLevel(node.children);
  };
  sortLevel(roots);
  return roots;
}

function processMatches(proc: ResourceProcess, query: string): boolean {
  return (
    proc.name.toLowerCase().includes(query) ||
    proc.user.toLowerCase().includes(query) ||
    String(proc.pid).includes(query)
  );
}

/** Keep matches plus the ancestors that lead to them, so the tree stays readable. */
export function filterProcessTree(nodes: ProcessNode[], query: string): ProcessNode[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return nodes;
  const walk = (node: ProcessNode): ProcessNode | null => {
    const children = node.children
      .map(walk)
      .filter((child): child is ProcessNode => child !== null);
    if (processMatches(node.process, needle) || children.length > 0) {
      return { process: node.process, children };
    }
    return null;
  };
  return nodes
    .map(walk)
    .filter((node): node is ProcessNode => node !== null);
}

export interface VisibleProcessRow {
  node: ProcessNode;
  depth: number;
}

/** Depth-first rows, skipping children of collapsed nodes. */
export function flattenVisibleRows(
  nodes: ProcessNode[],
  collapsed: ReadonlySet<number>,
  depth = 0,
  out: VisibleProcessRow[] = [],
): VisibleProcessRow[] {
  for (const node of nodes) {
    out.push({ node, depth });
    if (node.children.length > 0 && !collapsed.has(node.process.pid)) {
      flattenVisibleRows(node.children, collapsed, depth + 1, out);
    }
  }
  return out;
}

function formatBytes(bytes: number): string {
  const mib = bytes / (1024 * 1024);
  if (mib >= 1024) return `${(mib / 1024).toFixed(1)} GiB`;
  return `${mib.toFixed(mib >= 100 ? 0 : 1)} MiB`;
}

function formatPercent(value: number): string {
  return `${value.toFixed(1)}%`;
}

function formatRate(bytesPerSecond: number): string {
  if (!Number.isFinite(bytesPerSecond) || bytesPerSecond <= 0) return "0 B/s";
  const units = ["B/s", "KiB/s", "MiB/s", "GiB/s"];
  let value = bytesPerSecond;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index += 1;
  }
  return `${value.toFixed(index === 0 ? 0 : 1)} ${units[index]}`;
}

function formatUptime(
  seconds: number,
  t: (key: string, options?: Record<string, unknown>) => string,
): string {
  const total = Math.max(0, Math.floor(seconds));
  return t("resourcemonitor.uptimeFormat", {
    d: Math.floor(total / 86400),
    h: Math.floor((total % 86400) / 3600),
    m: Math.floor((total % 3600) / 60),
    s: total % 60,
  });
}

function TimeSeriesChart({
  label,
  valueLabel,
  values,
  strokeClass,
}: {
  label: string;
  valueLabel: string;
  values: number[];
  strokeClass: string;
}) {
  const width = 100;
  const height = 32;
  const points = values.map((value, index) => {
    const x = values.length > 1 ? (index / (values.length - 1)) * width : width;
    const clamped = Math.min(100, Math.max(0, value));
    const y = height - (clamped / 100) * height;
    return `${x.toFixed(2)},${y.toFixed(2)}`;
  });

  return (
    <Card>
      <CardBody className="space-y-2 p-3">
        <div className="flex items-baseline justify-between text-xs">
          <span className="text-zinc-500">{label}</span>
          <span className="font-mono">{valueLabel}</span>
        </div>
        <svg
          viewBox={`0 0 ${width} ${height}`}
          preserveAspectRatio="none"
          role="img"
          aria-label={label}
          className="h-16 w-full"
        >
          <line
            x1="0"
            y1={height / 2}
            x2={width}
            y2={height / 2}
            className="stroke-zinc-200 dark:stroke-zinc-800"
            strokeWidth="1"
            vectorEffect="non-scaling-stroke"
          />
          {points.length > 1 && (
            <polyline
              points={points.join(" ")}
              fill="none"
              strokeWidth="1.5"
              strokeLinejoin="round"
              strokeLinecap="round"
              vectorEffect="non-scaling-stroke"
              className={strokeClass}
            />
          )}
        </svg>
      </CardBody>
    </Card>
  );
}

function latestSample(history: ResourceSample[], key: "cpu_percent" | "memory_percent"): number {
  return history.at(-1)?.[key] ?? 0;
}

function UsageRing({
  percent,
  tone,
  label,
}: {
  percent: number;
  tone: "cpu" | "memory";
  label: string;
}) {
  const clamped = Math.min(100, Math.max(0, Number.isFinite(percent) ? percent : 0));
  const size = 64;
  const stroke = 6;
  const radius = (size - stroke) / 2;
  const circumference = 2 * Math.PI * radius;
  const dash = (clamped / 100) * circumference;
  return (
    <div className="relative h-16 w-16 shrink-0" role="img" aria-label={`${label} ${Math.round(clamped)}%`}>
      <svg viewBox={`0 0 ${size} ${size}`} width={size} height={size} className="-rotate-90" aria-hidden="true">
        <circle
          cx={size / 2}
          cy={size / 2}
          r={radius}
          fill="none"
          strokeWidth={stroke}
          className="stroke-[var(--nastra-color-surface-muted)]"
        />
        <circle
          cx={size / 2}
          cy={size / 2}
          r={radius}
          fill="none"
          strokeWidth={stroke}
          strokeLinecap="round"
          strokeDasharray={`${dash} ${Math.max(0, circumference - dash)}`}
          className={tone === "cpu" ? "stroke-sky-500" : "stroke-emerald-500"}
        />
      </svg>
      <span className="absolute inset-0 flex items-center justify-center text-[11px] font-semibold tabular-nums">
        {Math.round(clamped)}%
      </span>
    </div>
  );
}

function MetricCard({
  icon: Icon,
  title,
  children,
  ring,
}: {
  icon: LucideIcon;
  title: string;
  children: ReactNode;
  ring?: ReactNode;
}) {
  return (
    <Card className="flex items-center justify-between gap-3 p-4">
      <div className="min-w-0 flex-1 space-y-1.5">
        <div className="flex items-center gap-1.5 text-xs font-medium text-nui-text-muted">
          <Icon size={14} strokeWidth={2} />
          <span>{title}</span>
        </div>
        {children}
      </div>
      {ring}
    </Card>
  );
}

function useNow(intervalMs = 1000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), intervalMs);
    return () => window.clearInterval(id);
  }, [intervalMs]);
  return now;
}

function CpuDetail() {
  const { t } = useTranslation();
  const latest = useResourcesStore((state) => state.latest);
  const history = useResourcesStore((state) => state.history);
  if (!latest) return null;
  return (
    <div className="space-y-3">
      <TimeSeriesChart
        label={t("resourcemonitor.cpu")}
        valueLabel={formatPercent(latestSample(history, "cpu_percent"))}
        values={history.map((sample) => sample.cpu_percent)}
        strokeClass="stroke-sky-500"
      />
      <Card>
        <CardHeader>
          <h3 className="text-sm font-semibold">{t("resourcemonitor.cpuName")}</h3>
        </CardHeader>
        <CardBody className="space-y-2 p-3 text-xs">
          <div className="grid grid-cols-2 gap-3">
            <div>
              <p className="text-[11px] text-nui-text-muted">{t("resourcemonitor.temperature")}</p>
              <p className="font-mono text-sm">
                {latest.cpu.temperature_c != null
                  ? `${latest.cpu.temperature_c.toFixed(0)} °C`
                  : "—"}
              </p>
            </div>
            <div>
              <p className="text-[11px] text-nui-text-muted">{t("resourcemonitor.load")}</p>
              <p className="font-mono text-sm">
                {latest.load_average.map((value) => value.toFixed(2)).join(" / ")}
              </p>
            </div>
          </div>
          <div className="space-y-1.5 border-t border-nui-border pt-2">
            <p className="text-[11px] text-nui-text-muted">{t("resourcemonitor.perCore")}</p>
            {latest.cpu.per_core.map((value, index) => (
              <div key={index} className="flex items-center gap-2">
                <span className="w-12 shrink-0 font-mono text-[10px] text-nui-text-muted">
                  CPU {index}
                </span>
                <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-[var(--nastra-color-surface-muted)]">
                  <div
                    className="h-full rounded-full bg-sky-500"
                    style={{ width: `${Math.min(100, Math.max(0, value))}%` }}
                  />
                </div>
                <span className="w-12 shrink-0 text-right font-mono text-[11px]">
                  {value.toFixed(1)}%
                </span>
              </div>
            ))}
          </div>
        </CardBody>
      </Card>
    </div>
  );
}

function MemoryDetail() {
  const { t } = useTranslation();
  const latest = useResourcesStore((state) => state.latest);
  const history = useResourcesStore((state) => state.history);
  if (!latest) return null;
  const memory = latest.memory;
  const swapDevices = memory.swap_devices ?? [];
  const rows: Array<[string, string]> = [
    [t("resourcemonitor.memoryUsed"), `${formatBytes(memory.used_bytes)} / ${formatBytes(memory.total_bytes)}`],
    [t("resourcemonitor.memoryCached"), formatBytes(memory.cached_bytes)],
    [t("resourcemonitor.memoryBuffers"), formatBytes(memory.buffers_bytes)],
    [t("resourcemonitor.memoryFree"), formatBytes(memory.free_bytes)],
    [t("resourcemonitor.memoryAvailable"), formatBytes(memory.available_bytes)],
    [t("resourcemonitor.swap"), `${formatBytes(memory.swap_used_bytes)} / ${formatBytes(memory.swap_total_bytes)}`],
  ];
  return (
    <div className="space-y-3">
      <TimeSeriesChart
        label={t("resourcemonitor.memory")}
        valueLabel={formatPercent(latestSample(history, "memory_percent"))}
        values={history.map((sample) => sample.memory_percent)}
        strokeClass="stroke-emerald-500"
      />
      <Card>
        <CardHeader>
          <h3 className="text-sm font-semibold">{t("resourcemonitor.memoryName")}</h3>
        </CardHeader>
        <CardBody className="p-3 text-xs">
          <dl className="grid gap-x-6 gap-y-1.5 sm:grid-cols-2">
            {rows.map(([label, value]) => (
              <div key={label} className="flex items-baseline justify-between gap-3">
                <dt className="text-nui-text-muted">{label}</dt>
                <dd className="font-mono">{value}</dd>
              </div>
            ))}
          </dl>
        </CardBody>
      </Card>
      <Card>
        <CardHeader>
          <h3 className="text-sm font-semibold">{t("resourcemonitor.swapDevices")}</h3>
        </CardHeader>
        <CardBody className="p-3 text-xs">
          {swapDevices.length === 0 ? (
            <p className="text-nui-text-muted">{t("resourcemonitor.swapNoDevices")}</p>
          ) : (
            <div className="divide-y divide-nui-border">
              {swapDevices.map((device) => (
                <div key={device.name} className="py-2 first:pt-0 last:pb-0">
                  <div className="flex flex-wrap items-baseline justify-between gap-2">
                    <div className="flex min-w-0 items-center gap-2">
                      <Badge tone={device.kind === "zram" ? "default" : "muted"}>
                        {t(`resourcemonitor.swapKind.${device.kind}`)}
                      </Badge>
                      <span className="truncate font-mono">{device.name}</span>
                    </div>
                    <span className="font-mono">
                      {formatBytes(device.used_bytes)} / {formatBytes(device.size_bytes)}
                    </span>
                  </div>
                  <div className="mt-1 flex flex-wrap gap-x-4 gap-y-0.5 text-[11px] text-nui-text-muted">
                    <span>
                      {t("resourcemonitor.swapPriority")}: {device.priority}
                    </span>
                    {device.comp_algorithm && (
                      <span>
                        {t("resourcemonitor.swapCompression")}: {device.comp_algorithm}
                      </span>
                    )}
                    {device.orig_data_size != null && (
                      <span>
                        {t("resourcemonitor.swapOrigData")}: {formatBytes(device.orig_data_size)}
                      </span>
                    )}
                    {device.compressed_data_size != null && (
                      <span>
                        {t("resourcemonitor.swapCompressedData")}: {formatBytes(device.compressed_data_size)}
                      </span>
                    )}
                    {device.mem_used_total != null && (
                      <span>
                        {t("resourcemonitor.swapMemUsed")}: {formatBytes(device.mem_used_total)}
                      </span>
                    )}
                  </div>
                </div>
              ))}
            </div>
          )}
        </CardBody>
      </Card>
    </div>
  );
}

function NetworkDetail() {
  const { t } = useTranslation();
  const latest = useResourcesStore((state) => state.latest);
  const network = latest?.network;
  if (!latest || !network) return null;
  return (
    <div className="space-y-3">
      <Card>
        <CardBody className="grid grid-cols-2 gap-4 p-4 text-xs">
          <div>
            <p className="flex items-center gap-1 text-[11px] text-nui-text-muted">
              <ArrowUp size={12} strokeWidth={2} />
              {t("resourcemonitor.send")}
            </p>
            <p className="font-mono text-lg">{formatRate(network.tx_bytes_per_sec)}</p>
            <p className="font-mono text-[11px] text-nui-text-muted">
              {t("resourcemonitor.totalTx")}: {formatBytes(network.tx_total_bytes)}
            </p>
          </div>
          <div>
            <p className="flex items-center gap-1 text-[11px] text-nui-text-muted">
              <ArrowDown size={12} strokeWidth={2} />
              {t("resourcemonitor.receive")}
            </p>
            <p className="font-mono text-lg">{formatRate(network.rx_bytes_per_sec)}</p>
            <p className="font-mono text-[11px] text-nui-text-muted">
              {t("resourcemonitor.totalRx")}: {formatBytes(network.rx_total_bytes)}
            </p>
          </div>
        </CardBody>
      </Card>
      <Card>
        <CardHeader>
          <h3 className="text-sm font-semibold">{t("resourcemonitor.interface")}</h3>
        </CardHeader>
        <CardBody className="overflow-x-auto p-0">
          {network.interfaces.length === 0 ? (
            <p className="p-4 text-xs text-nui-text-muted">{t("resourcemonitor.noInterfaces")}</p>
          ) : (
            <table className="w-full text-left text-xs">
              <thead>
                <tr className="text-[11px] text-nui-text-muted">
                  <th scope="col" className="px-3 py-2 font-medium">
                    {t("resourcemonitor.interface")}
                  </th>
                  <th scope="col" className="px-3 py-2 text-right font-medium">
                    {t("resourcemonitor.send")}
                  </th>
                  <th scope="col" className="px-3 py-2 text-right font-medium">
                    {t("resourcemonitor.receive")}
                  </th>
                  <th scope="col" className="px-3 py-2 text-right font-medium">
                    {t("resourcemonitor.totalTx")}
                  </th>
                  <th scope="col" className="px-3 py-2 text-right font-medium">
                    {t("resourcemonitor.totalRx")}
                  </th>
                </tr>
              </thead>
              <tbody>
                {network.interfaces.map((iface) => (
                  <tr key={iface.name} className="border-t border-nui-border">
                    <td className="px-3 py-2 font-mono">{iface.name}</td>
                    <td className="px-3 py-2 text-right font-mono">
                      {formatRate(iface.tx_bytes_per_sec)}
                    </td>
                    <td className="px-3 py-2 text-right font-mono">
                      {formatRate(iface.rx_bytes_per_sec)}
                    </td>
                    <td className="px-3 py-2 text-right font-mono">
                      {formatBytes(iface.tx_total_bytes)}
                    </td>
                    <td className="px-3 py-2 text-right font-mono">
                      {formatBytes(iface.rx_total_bytes)}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </CardBody>
      </Card>
    </div>
  );
}

type StatusPanel = "overview" | "cpu" | "memory" | "network";

function OverviewTab() {
  const { t } = useTranslation();
  const api = useApiClient();
  const latest = useResourcesStore((state) => state.latest);
  const error = useResourcesStore((state) => state.error);
  const system = useQuery({
    queryKey: ["system"],
    queryFn: ({ signal }) => api.get<SystemInfo>("/api/v1/system", undefined, signal),
    retry: 0,
  });
  const now = useNow(1000);
  const [panel, setPanel] = useState<StatusPanel>("overview");

  if (!latest) {
    return (
      <div className="flex-1 overflow-auto p-1">
        {error ? (
          <ErrorState
            compact
            title={errorInfoTitle(error.code, error.status, t)}
            detail={error.message}
          />
        ) : (
          <LoadingState compact label={t("resourcemonitor.loading")} />
        )}
      </div>
    );
  }

  const memory = latest.memory;
  const memoryPercent =
    memory.total_bytes > 0 ? (memory.used_bytes / memory.total_bytes) * 100 : 0;
  const network = latest.network ?? {
    rx_bytes_per_sec: 0,
    tx_bytes_per_sec: 0,
    rx_total_bytes: 0,
    tx_total_bytes: 0,
    interfaces: [],
  };
  const disks = latest.disks ?? [];
  const diskRead = disks.reduce((sum, disk) => sum + disk.read_bytes_per_sec, 0);
  const diskWrite = disks.reduce((sum, disk) => sum + disk.write_bytes_per_sec, 0);
  const uptimeSeconds =
    system.data !== undefined
      ? system.data.uptime_seconds +
        (system.dataUpdatedAt > 0 ? (now - system.dataUpdatedAt) / 1000 : 0)
      : null;
  const panels: Array<{ id: StatusPanel; labelKey: string }> = [
    { id: "overview", labelKey: "resourcemonitor.overviewTabs.overview" },
    { id: "cpu", labelKey: "resourcemonitor.overviewTabs.cpu" },
    { id: "memory", labelKey: "resourcemonitor.overviewTabs.memory" },
    { id: "network", labelKey: "resourcemonitor.overviewTabs.network" },
  ];

  return (
    <div className="flex flex-1 flex-col overflow-hidden">
      <div
        role="tablist"
        aria-label={t("resourcemonitor.views.overview")}
        className="mb-3 flex shrink-0 items-center gap-1 border-b border-nui-border"
      >
        {panels.map((entry) => {
          const active = panel === entry.id;
          return (
            <button
              key={entry.id}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => setPanel(entry.id)}
              className={
                "nui-interactive -mb-px border-b-2 px-3 py-1.5 text-xs " +
                (active
                  ? "border-[var(--nastra-color-accent)] font-medium text-[var(--nastra-color-accent)]"
                  : "border-transparent text-nui-text-muted hover:text-nui-text")
              }
            >
              {t(entry.labelKey)}
            </button>
          );
        })}
      </div>

      <div className="min-h-0 flex-1 overflow-auto pr-1">
        {panel === "overview" && (
          <div className="space-y-3">
            {system.isError && (
              <ErrorState
                compact
                title={apiErrorTitle(system.error, t)}
                detail={apiErrorDetail(system.error)}
                onRetry={() => void system.refetch()}
              />
            )}
            <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
              <MetricCard icon={Server} title={t("resourcemonitor.host")}>
                <p className="truncate text-base font-semibold">{system.data?.hostname ?? "—"}</p>
                <p className="text-[11px] text-nui-text-muted">{t("resourcemonitor.uptime")}</p>
                <p className="font-mono text-sm">
                  {uptimeSeconds !== null ? formatUptime(uptimeSeconds, t) : "—"}
                </p>
              </MetricCard>

              <MetricCard icon={Cpu} title={t("resourcemonitor.cpuName")}>
                <div className="flex items-baseline justify-between gap-2 text-xs">
                  <span className="text-nui-text-muted">{t("resourcemonitor.temperature")}</span>
                  <span className="font-mono">
                    {latest.cpu.temperature_c != null
                      ? `${latest.cpu.temperature_c.toFixed(0)} °C`
                      : "—"}
                  </span>
                </div>
                <div className="flex items-baseline justify-between gap-2 text-xs">
                  <span className="text-nui-text-muted">{t("resourcemonitor.load")}</span>
                  <span className="font-mono">
                    {latest.load_average.map((value) => value.toFixed(2)).join(" / ")}
                  </span>
                </div>
              </MetricCard>

              <MetricCard
                icon={MemoryStick}
                title={t("resourcemonitor.memoryName")}
                ring={
                  <UsageRing
                    percent={memoryPercent}
                    tone="memory"
                    label={t("resourcemonitor.memoryName")}
                  />
                }
              >
                <div className="flex items-baseline justify-between gap-1 text-xs">
                  <span className="shrink-0 whitespace-nowrap text-nui-text-muted">
                    {t("resourcemonitor.memoryUsed")}
                  </span>
                  <span className="truncate font-mono text-[11px]">
                    {formatBytes(memory.used_bytes)} / {formatBytes(memory.total_bytes)}
                  </span>
                </div>
                <dl className="space-y-0.5 pt-0.5 text-[11px]">
                  <div className="flex items-baseline justify-between gap-2">
                    <dt className="text-nui-text-muted">{t("resourcemonitor.memoryFree")}</dt>
                    <dd className="font-mono">{formatBytes(memory.free_bytes)}</dd>
                  </div>
                  <div className="flex items-baseline justify-between gap-2">
                    <dt className="text-nui-text-muted">{t("resourcemonitor.memoryAvailable")}</dt>
                    <dd className="font-mono">{formatBytes(memory.available_bytes)}</dd>
                  </div>
                  <div className="flex items-baseline justify-between gap-2">
                    <dt className="text-nui-text-muted">{t("resourcemonitor.memoryCached")}</dt>
                    <dd className="font-mono">{formatBytes(memory.cached_bytes)}</dd>
                  </div>
                  <div className="flex items-baseline justify-between gap-2">
                    <dt className="text-nui-text-muted">{t("resourcemonitor.memoryBuffers")}</dt>
                    <dd className="font-mono">{formatBytes(memory.buffers_bytes)}</dd>
                  </div>
                </dl>
              </MetricCard>

              <MetricCard icon={Network} title={t("resourcemonitor.network")}>
                <div className="grid grid-cols-2 gap-3 pt-1">
                  <div>
                    <p className="flex items-center gap-1 text-[11px] text-nui-text-muted">
                      <ArrowUp size={12} strokeWidth={2} />
                      {t("resourcemonitor.send")}
                    </p>
                    <p className="font-mono text-sm">{formatRate(network.tx_bytes_per_sec)}</p>
                  </div>
                  <div>
                    <p className="flex items-center gap-1 text-[11px] text-nui-text-muted">
                      <ArrowDown size={12} strokeWidth={2} />
                      {t("resourcemonitor.receive")}
                    </p>
                    <p className="font-mono text-sm">{formatRate(network.rx_bytes_per_sec)}</p>
                  </div>
                </div>
              </MetricCard>

              <MetricCard icon={HardDrive} title={t("resourcemonitor.disk")}>
                <div className="grid grid-cols-2 gap-3 pt-1">
                  <div>
                    <p className="text-[11px] text-nui-text-muted">{t("resourcemonitor.read")}</p>
                    <p className="font-mono text-sm">{formatRate(diskRead)}</p>
                  </div>
                  <div>
                    <p className="text-[11px] text-nui-text-muted">{t("resourcemonitor.write")}</p>
                    <p className="font-mono text-sm">{formatRate(diskWrite)}</p>
                  </div>
                </div>
              </MetricCard>
            </div>

            <Card>
              <CardHeader>
                <h3 className="text-sm font-semibold">{t("resourcemonitor.diskInfo")}</h3>
              </CardHeader>
              <CardBody className="overflow-x-auto p-0">
                {disks.length === 0 ? (
                  <p className="p-4 text-xs text-nui-text-muted">{t("resourcemonitor.noDisks")}</p>
                ) : (
                  <table className="w-full text-left text-xs">
                    <thead>
                      <tr className="text-[11px] text-nui-text-muted">
                        <th scope="col" className="w-10 px-3 py-2 font-medium">#</th>
                        <th scope="col" className="px-3 py-2 font-medium">
                          {t("resourcemonitor.diskColumns.device")}
                        </th>
                        <th scope="col" className="px-3 py-2 text-right font-medium">
                          {t("resourcemonitor.temperature")}
                        </th>
                        <th scope="col" className="px-3 py-2 text-right font-medium">
                          {t("resourcemonitor.busy")}
                        </th>
                        <th scope="col" className="px-3 py-2 text-right font-medium">
                          {t("resourcemonitor.read")}
                        </th>
                        <th scope="col" className="px-3 py-2 text-right font-medium">
                          {t("resourcemonitor.write")}
                        </th>
                        <th scope="col" className="px-3 py-2 font-medium">
                          {t("resourcemonitor.purpose")}
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      {disks.map((disk, index) => {
                        const isSystem = disk.mountpoints.includes("/");
                        const purpose = isSystem
                          ? t("resourcemonitor.systemInstall")
                          : disk.mountpoints.length > 0
                            ? disk.mountpoints.join(", ")
                            : t("resourcemonitor.unmounted");
                        return (
                          <tr key={disk.name} className="border-t border-nui-border">
                            <td className="px-3 py-2 text-nui-text-muted">{index + 1}</td>
                            <td className="px-3 py-2">
                              <div className="flex items-center gap-2">
                                <HardDrive
                                  size={15}
                                  strokeWidth={2}
                                  className="shrink-0 text-nui-text-muted"
                                />
                                <div className="min-w-0">
                                  <div className="truncate font-medium">
                                    {disk.name}
                                    {disk.model && disk.model !== disk.name
                                      ? ` · ${disk.model}`
                                      : ""}
                                  </div>
                                  <div className="text-[11px] text-nui-text-muted">
                                    {formatBytes(disk.size_bytes)}
                                  </div>
                                </div>
                              </div>
                            </td>
                            <td className="px-3 py-2 text-right font-mono">
                              {disk.temperature_c != null
                                ? `${disk.temperature_c.toFixed(0)} °C`
                                : "—"}
                            </td>
                            <td className="px-3 py-2 text-right font-mono">
                              {formatPercent(disk.busy_percent)}
                            </td>
                            <td className="px-3 py-2 text-right font-mono">
                              {formatRate(disk.read_bytes_per_sec)}
                            </td>
                            <td className="px-3 py-2 text-right font-mono">
                              {formatRate(disk.write_bytes_per_sec)}
                            </td>
                            <td className="px-3 py-2">{purpose}</td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                )}
              </CardBody>
            </Card>
          </div>
        )}
        {panel === "cpu" && <CpuDetail />}
        {panel === "memory" && <MemoryDetail />}
        {panel === "network" && <NetworkDetail />}
      </div>
    </div>
  );
}

function ProcessesTab() {
  const { t } = useTranslation();
  const latest = useResourcesStore((state) => state.latest);
  const error = useResourcesStore((state) => state.error);
  const [query, setQuery] = useState("");
  const [sortKey, setSortKey] = useState<ProcessSortKey>("cpu");
  const [collapsed, setCollapsed] = useState<Set<number>>(new Set());

  const tree = useMemo(
    () => buildProcessTree(latest?.processes ?? [], sortKey),
    [latest, sortKey],
  );
  const visibleTree = useMemo(() => filterProcessTree(tree, query), [tree, query]);
  // A search should always reveal matches, even inside collapsed branches.
  const searching = query.trim().length > 0;
  const rows = useMemo(
    () => flattenVisibleRows(visibleTree, searching ? new Set<number>() : collapsed),
    [visibleTree, collapsed, searching],
  );

  function toggleCollapsed(pid: number) {
    setCollapsed((previous) => {
      const next = new Set(previous);
      if (next.has(pid)) next.delete(pid);
      else next.add(pid);
      return next;
    });
  }

  return (
    <Card className="flex h-full min-h-0 flex-col">
      <CardHeader className="flex-wrap gap-2">
        <div className="flex items-center gap-2">
          <h2 className="text-sm font-semibold">{t("resourcemonitor.views.processes")}</h2>
          {latest && (
            <span className="text-[11px] text-nui-text-muted">
              {t("resourcemonitor.processes", { count: latest.process_count })}
            </span>
          )}
        </div>
        <div className="flex items-center gap-2">
          <label className="relative">
            <Search
              size={14}
              strokeWidth={2}
              className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-nui-text-subtle"
            />
            <input
              type="search"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder={t("resourcemonitor.searchPlaceholder")}
              aria-label={t("resourcemonitor.searchPlaceholder")}
              className="h-8 w-44 rounded-nui-sm border border-nui-border bg-transparent pl-7 pr-2 text-xs outline-none focus:border-[var(--nastra-color-border-strong)]"
            />
          </label>
          <label className="flex items-center gap-1 text-xs text-nui-text-muted">
            <span>{t("resourcemonitor.sort.label")}</span>
            <select
              value={sortKey}
              onChange={(event) => setSortKey(event.target.value as ProcessSortKey)}
              aria-label={t("resourcemonitor.sort.label")}
              className="h-8 rounded-nui-sm border border-nui-border bg-transparent px-1 text-xs text-nui-text"
            >
              <option value="cpu">{t("resourcemonitor.sort.cpu")}</option>
              <option value="memory">{t("resourcemonitor.sort.memory")}</option>
              <option value="pid">{t("resourcemonitor.sort.pid")}</option>
              <option value="name">{t("resourcemonitor.sort.name")}</option>
            </select>
          </label>
        </div>
      </CardHeader>
      <CardBody className="min-h-0 flex-1 overflow-auto p-3">
        {error && !latest && (
          <ErrorState
            compact
            title={errorInfoTitle(error.code, error.status, t)}
            detail={error.message}
          />
        )}
        {!error && !latest && (
          <LoadingState compact label={t("resourcemonitor.loading")} />
        )}
        {latest && rows.length === 0 && (
          <p className="py-4 text-xs text-nui-text-muted">{t("resourcemonitor.noProcesses")}</p>
        )}
        {latest && rows.length > 0 && (
          <div className="text-xs">
            <div className="sticky top-0 flex gap-2 bg-nui-surface py-1 text-[10px] text-nui-text-muted">
              <span className="flex-1">{t("resourcemonitor.col.name")}</span>
              <span className="w-16 truncate text-right">{t("resourcemonitor.col.user")}</span>
              <span className="w-14 text-right">{t("resourcemonitor.col.cpu")}</span>
              <span className="w-20 text-right">{t("resourcemonitor.col.memory")}</span>
            </div>
            <ul>
              {rows.map(({ node, depth }) => {
                const proc = node.process;
                const hasChildren = node.children.length > 0;
                const isCollapsed = !searching && collapsed.has(proc.pid);
                return (
                  <li
                    key={proc.pid}
                    className="flex items-center gap-2 rounded-nui-xs py-0.5 hover:bg-[var(--nastra-color-surface-hover)]"
                    style={{ paddingLeft: depth * 14 }}
                  >
                    <span className="flex min-w-0 flex-1 items-center gap-1">
                      {hasChildren ? (
                        <button
                          type="button"
                          aria-expanded={!isCollapsed}
                          aria-label={
                            isCollapsed
                              ? t("resourcemonitor.expand")
                              : t("resourcemonitor.collapse")
                          }
                          onClick={() => toggleCollapsed(proc.pid)}
                          className="shrink-0 text-nui-text-subtle hover:text-nui-text"
                        >
                          {isCollapsed ? (
                            <ChevronRight size={12} strokeWidth={2} />
                          ) : (
                            <ChevronDown size={12} strokeWidth={2} />
                          )}
                        </button>
                      ) : (
                        <span className="w-3 shrink-0" />
                      )}
                      <span className="truncate">{proc.name}</span>
                      <span className="shrink-0 font-mono text-[10px] text-nui-text-subtle">
                        {proc.pid}
                      </span>
                    </span>
                    <span className="w-16 truncate text-right text-nui-text-muted">{proc.user}</span>
                    <span className="w-14 text-right font-mono">{proc.cpu_percent.toFixed(1)}%</span>
                    <span className="w-20 text-right font-mono">
                      {formatBytes(proc.memory_bytes)}
                    </span>
                  </li>
                );
              })}
            </ul>
          </div>
        )}
      </CardBody>
    </Card>
  );
}

function TasksTab({ jobs }: { jobs: Job[] }) {
  const { t } = useTranslation();
  const { windows, activeKey, closeWindow } = useWindowStore();

  return (
    <Card className="flex h-full min-h-0 flex-col">
      <CardHeader>
        <h2 className="text-sm font-semibold">{t("resourcemonitor.views.tasks")}</h2>
      </CardHeader>
      <CardBody className="min-h-0 flex-1 space-y-4 overflow-auto p-3 text-xs">
        <div>
          <h3 className="mb-2 text-xs font-medium text-nui-text-muted">
            {t("resourcemonitor.windows")}
          </h3>
          {windows.length === 0 && (
            <p className="text-xs text-nui-text-muted">{t("resourcemonitor.noWindows")}</p>
          )}
          <ul className="space-y-1">
            {windows.map((win) => (
              <li key={win.key} className="flex items-center gap-2">
                <AppIcon
                  appId={win.key}
                  label={t(`nav.${win.key}`)}
                  size={18}
                  tile={false}
                  className="text-nui-text-muted"
                />
                <span className="flex-1 truncate">{t(`nav.${win.key}`)}</span>
                {win.minimized && <Badge tone="muted">{t("resourcemonitor.minimized")}</Badge>}
                {activeKey === win.key && !win.minimized && (
                  <Badge tone="default">{t("resourcemonitor.active")}</Badge>
                )}
                <Button size="sm" variant="ghost" onClick={() => closeWindow(win.key)}>
                  {t("taskbar.close")}
                </Button>
              </li>
            ))}
          </ul>
        </div>

        <div>
          <h3 className="mb-2 text-xs font-medium text-nui-text-muted">
            {t("resourcemonitor.jobs")}
          </h3>
          {jobs.length === 0 && (
            <p className="text-xs text-nui-text-muted">{t("resourcemonitor.noJobs")}</p>
          )}
          <ul className="space-y-1">
            {jobs.map((job) => (
              <li key={job.id} className="flex items-center gap-2">
                <Badge tone={STATUS_TONES[job.status]}>{job.status}</Badge>
                <span className="truncate font-mono text-nui-text-muted">
                  {job.action} → {job.target}
                </span>
              </li>
            ))}
          </ul>
          <p className="mt-3 text-[10px] text-nui-text-subtle">
            {t("resourcemonitor.placeholderNote")}
          </p>
        </div>
      </CardBody>
    </Card>
  );
}

const MONITOR_TABS: Array<{ id: ResourceTab; labelKey: string; icon: LucideIcon }> = [
  { id: "overview", labelKey: "resourcemonitor.views.overview", icon: Gauge },
  { id: "processes", labelKey: "resourcemonitor.views.processes", icon: List },
  { id: "tasks", labelKey: "resourcemonitor.views.tasks", icon: Layers },
];

/** Resource monitor sidebar navigation, rendered on the window chrome. */
export function MonitorNav() {
  const { t } = useTranslation();
  const tab = useResourcesStore((state) => state.tab);
  const setTab = useResourcesStore((state) => state.setTab);

  return (
    <SidebarNav aria-label={t("resourcemonitor.title")}>
      {MONITOR_TABS.map(({ id, labelKey, icon: Icon }) => {
        const active = tab === id;
        return (
          <button
            key={id}
            type="button"
            aria-current={active ? "page" : undefined}
            className={navItemClass(active)}
            onClick={() => setTab(id)}
          >
            <Icon size={15} strokeWidth={2} className="shrink-0" />
            <span className="truncate">{t(labelKey)}</span>
          </button>
        );
      })}
    </SidebarNav>
  );
}

/**
 * Resource monitor page (独立应用 `/app/monitor`): overview cards + disk table
 * (运行状态), the process tree (进程管理) and open windows/jobs. It shares the
 * single shell resource feed with the desktop widgets. Polling stops when the
 * last consumer unmounts.
 */
export function MonitorPage({ jobs = PLACEHOLDER_JOBS }: { jobs?: Job[] }) {
  const tab = useResourcesStore((state) => state.tab);
  useResourceFeed(true);

  return (
    <div className="flex h-full min-h-0 flex-col">
      {tab === "overview" && <OverviewTab />}
      {tab === "processes" && <ProcessesTab />}
      {tab === "tasks" && <TasksTab jobs={jobs} />}
    </div>
  );
}
