import { useEffect, useRef, useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ChevronLeft, ChevronRight, Settings2 } from "lucide-react";
import {
  Badge,
  Card,
  CardBody,
  CardHeader,
  ErrorState,
  LoadingState,
  cn,
  type BadgeTone,
} from "@nastra/ui";
import {
  apiErrorDetail,
  apiErrorTitle,
  errorInfoTitle,
  useApiClient,
  type ModuleState,
  type ModuleSummary,
  type SystemInfo,
} from "@nastra/api";
import { useWidgetsStore } from "@nastra/settings/store";
import { useAppActions } from "../hooks/useAppActions";
import { useResourceFeed } from "../hooks/useResourceFeed";
import { useResourcesStore, useWindowStore, type WidgetId } from "../store";

const STATE_TONES: Record<ModuleState, BadgeTone> = {
  active: "success",
  external: "default",
  degraded: "warning",
  disabled: "muted",
  unavailable: "danger",
};

interface StorageFilesystem {
  device: string;
  mountpoint: string;
  fstype: string;
  size_bytes: number;
  used_bytes: number;
  mounted: boolean;
}

interface FilesystemsResponse {
  filesystems: StorageFilesystem[];
  warning?: string;
}

function formatBytes(bytes: number): string {
  const mib = bytes / (1024 * 1024);
  if (mib >= 1024) return `${(mib / 1024).toFixed(1)} GiB`;
  if (mib >= 1) return `${mib.toFixed(mib >= 100 ? 0 : 1)} MiB`;
  return `${Math.max(0, Math.round(bytes))} B`;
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

function useNow(intervalMs = 1000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), intervalMs);
    return () => window.clearInterval(id);
  }, [intervalMs]);
  return now;
}

function Meter({
  percent,
  tone = "accent",
}: {
  percent: number;
  tone?: "accent" | "emerald";
}) {
  const clamped = Math.min(100, Math.max(0, Number.isFinite(percent) ? percent : 0));
  return (
    <div className="h-1.5 w-full overflow-hidden rounded-full bg-[var(--nastra-color-surface-muted)]">
      <div
        className={cn(
          "h-full rounded-full transition-[width] duration-300 ease-nui-standard",
          tone === "emerald" ? "bg-emerald-500" : "bg-[var(--nastra-color-accent)]",
        )}
        style={{ width: `${clamped}%` }}
      />
    </div>
  );
}

function WidgetHeader({ title, extra }: { title: string; extra?: ReactNode }) {
  return (
    <CardHeader className="px-3 py-2">
      <h3 className="text-xs font-semibold">{title}</h3>
      {extra}
    </CardHeader>
  );
}

function StatusWidget() {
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
  const memory = latest?.memory;
  const memoryPercent =
    memory && memory.total_bytes > 0 ? (memory.used_bytes / memory.total_bytes) * 100 : 0;
  const uptimeSeconds =
    system.data !== undefined
      ? system.data.uptime_seconds +
        (system.dataUpdatedAt > 0 ? (now - system.dataUpdatedAt) / 1000 : 0)
      : null;

  return (
    <Card className="shadow-nui-card">
      <WidgetHeader
        title={t("widgets.status")}
        extra={
          system.data?.hostname ? (
            <span className="truncate font-mono text-[10px] text-nui-text-muted">
              {system.data.hostname}
            </span>
          ) : undefined
        }
      />
      <CardBody className="space-y-2.5 p-3 text-xs">
        {!latest && !error && <LoadingState compact label={t("widgets.loading")} />}
        {!latest && error && (
          <ErrorState compact title={errorInfoTitle(error.code, error.status, t)} detail={error.message} />
        )}
        {latest && memory && (
          <>
            <div className="space-y-1">
              <div className="flex items-baseline justify-between gap-2">
                <span className="text-nui-text-muted">{t("widgets.cpu")}</span>
                <span className="font-mono">{latest.cpu.total_percent.toFixed(1)}%</span>
              </div>
              <Meter percent={latest.cpu.total_percent} />
            </div>
            <div className="space-y-1">
              <div className="flex items-baseline justify-between gap-2">
                <span className="text-nui-text-muted">{t("widgets.memory")}</span>
                <span className="font-mono">
                  {memoryPercent.toFixed(1)}% · {formatBytes(memory.used_bytes)} /{" "}
                  {formatBytes(memory.total_bytes)}
                </span>
              </div>
              <Meter percent={memoryPercent} tone="emerald" />
              <dl className="grid grid-cols-3 gap-1 pt-0.5 text-[10px] text-nui-text-muted">
                <div>
                  <dt>{t("resourcemonitor.memoryCached")}</dt>
                  <dd className="truncate font-mono text-nui-text">
                    {formatBytes(memory.cached_bytes)}
                  </dd>
                </div>
                <div>
                  <dt>{t("resourcemonitor.memoryBuffers")}</dt>
                  <dd className="truncate font-mono text-nui-text">
                    {formatBytes(memory.buffers_bytes)}
                  </dd>
                </div>
                <div>
                  <dt>{t("resourcemonitor.memoryFree")}</dt>
                  <dd className="truncate font-mono text-nui-text">
                    {formatBytes(memory.free_bytes)}
                  </dd>
                </div>
              </dl>
            </div>
            <div className="flex items-baseline justify-between gap-2 border-t border-nui-border pt-1.5 text-[11px]">
              <span className="text-nui-text-muted">{t("widgets.uptime")}</span>
              <span className="font-mono">
                {uptimeSeconds !== null ? formatUptime(uptimeSeconds, t) : "—"}
              </span>
            </div>
          </>
        )}
      </CardBody>
    </Card>
  );
}

function NetworkWidget() {
  const { t } = useTranslation();
  const latest = useResourcesStore((state) => state.latest);
  const error = useResourcesStore((state) => state.error);
  const network = latest?.network;

  return (
    <Card className="shadow-nui-card">
      <WidgetHeader title={t("widgets.network")} />
      <CardBody className="space-y-2 p-3 text-xs">
        {!latest && (
          error ? (
            <ErrorState compact title={errorInfoTitle(error.code, error.status, t)} detail={error.message} />
          ) : (
            <LoadingState compact label={t("widgets.loading")} />
          )
        )}
        {latest && network && (
          <div className="grid grid-cols-2 gap-3">
            <div>
              <p className="text-[11px] text-nui-text-muted">{t("widgets.send")}</p>
              <p className="font-mono text-sm">{formatRate(network.tx_bytes_per_sec)}</p>
            </div>
            <div>
              <p className="text-[11px] text-nui-text-muted">{t("widgets.receive")}</p>
              <p className="font-mono text-sm">{formatRate(network.rx_bytes_per_sec)}</p>
            </div>
          </div>
        )}
      </CardBody>
    </Card>
  );
}

function DiskIoWidget() {
  const { t } = useTranslation();
  const latest = useResourcesStore((state) => state.latest);
  const error = useResourcesStore((state) => state.error);
  const disks = latest?.disks ?? [];
  const read = disks.reduce((sum, disk) => sum + disk.read_bytes_per_sec, 0);
  const write = disks.reduce((sum, disk) => sum + disk.write_bytes_per_sec, 0);

  return (
    <Card className="shadow-nui-card">
      <WidgetHeader title={t("widgets.diskIo")} />
      <CardBody className="space-y-2 p-3 text-xs">
        {!latest && (
          error ? (
            <ErrorState compact title={errorInfoTitle(error.code, error.status, t)} detail={error.message} />
          ) : (
            <LoadingState compact label={t("widgets.loading")} />
          )
        )}
        {latest && (
          <>
            <div className="grid grid-cols-2 gap-3">
              <div>
                <p className="text-[11px] text-nui-text-muted">{t("widgets.read")}</p>
                <p className="font-mono text-sm">{formatRate(read)}</p>
              </div>
              <div>
                <p className="text-[11px] text-nui-text-muted">{t("widgets.write")}</p>
                <p className="font-mono text-sm">{formatRate(write)}</p>
              </div>
            </div>
            {disks.length > 0 && (
              <ul className="space-y-1.5 border-t border-nui-border pt-1.5 text-[11px]">
                {disks.slice(0, 4).map((disk) => (
                  <li key={disk.name} className="space-y-1">
                    <div className="flex items-baseline justify-between gap-2">
                      <span className="truncate font-mono">{disk.name}</span>
                      <span className="shrink-0 font-mono text-nui-text-muted">
                        {disk.busy_percent.toFixed(0)}%
                      </span>
                    </div>
                    <Meter percent={disk.busy_percent} />
                  </li>
                ))}
              </ul>
            )}
          </>
        )}
      </CardBody>
    </Card>
  );
}

function SpaceWidget() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["storage", "filesystems"],
    queryFn: ({ signal }) =>
      api.get<FilesystemsResponse>("/api/v1/storage/filesystems", undefined, signal),
    retry: 0,
    refetchInterval: 15000,
  });
  const filesystems = (query.data?.filesystems ?? []).filter(
    (fs) => fs.mounted && fs.size_bytes > 0,
  );

  return (
    <Card className="shadow-nui-card">
      <WidgetHeader title={t("widgets.space")} />
      <CardBody className="space-y-2.5 p-3 text-xs">
        {query.isPending && <LoadingState compact label={t("widgets.loading")} />}
        {query.isError && (
          <ErrorState
            compact
            title={apiErrorTitle(query.error, t)}
            detail={apiErrorDetail(query.error)}
            onRetry={() => void query.refetch()}
          />
        )}
        {query.data && filesystems.length === 0 && (
          <p className="text-nui-text-muted">{t("widgets.noSpace")}</p>
        )}
        {filesystems.map((fs) => {
          const percent = fs.size_bytes > 0 ? (fs.used_bytes / fs.size_bytes) * 100 : 0;
          return (
            <div key={`${fs.device}-${fs.mountpoint}`} className="space-y-1">
              <div className="flex items-baseline justify-between gap-2">
                <span className="truncate font-mono text-[11px]">{fs.mountpoint}</span>
                <span className="shrink-0 font-mono text-[11px] text-nui-text-muted">
                  {formatBytes(fs.used_bytes)} / {formatBytes(fs.size_bytes)}
                </span>
              </div>
              <Meter percent={percent} />
            </div>
          );
        })}
      </CardBody>
    </Card>
  );
}

function SystemWidget() {
  const { t } = useTranslation();
  const api = useApiClient();
  const query = useQuery({
    queryKey: ["system"],
    queryFn: ({ signal }) => api.get<SystemInfo>("/api/v1/system", undefined, signal),
    retry: 0,
  });

  return (
    <Card className="shadow-nui-card">
      <WidgetHeader title={t("widgets.system")} />
      <CardBody className="p-3 text-xs">
        {query.isPending && <LoadingState compact label={t("widgets.loading")} />}
        {query.isError && (
          <ErrorState
            compact
            title={apiErrorTitle(query.error, t)}
            detail={apiErrorDetail(query.error)}
            onRetry={() => void query.refetch()}
          />
        )}
        {query.data && (
          <dl className="space-y-1">
            <div className="flex justify-between gap-2">
              <dt className="text-nui-text-muted">{t("dashboard.hostname")}</dt>
              <dd className="truncate font-mono">{query.data.hostname}</dd>
            </div>
            <div className="flex justify-between gap-2">
              <dt className="text-nui-text-muted">{t("dashboard.distribution")}</dt>
              <dd className="truncate font-mono">{query.data.distro}</dd>
            </div>
            <div className="flex justify-between gap-2">
              <dt className="text-nui-text-muted">{t("dashboard.uptime")}</dt>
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
    <Card className="shadow-nui-card">
      <WidgetHeader title={t("widgets.modules")} />
      <CardBody className="p-3 text-xs">
        {query.isPending && <LoadingState compact label={t("widgets.loading")} />}
        {query.isError && (
          <ErrorState
            compact
            title={apiErrorTitle(query.error, t)}
            detail={apiErrorDetail(query.error)}
            onRetry={() => void query.refetch()}
          />
        )}
        {query.data && query.data.length === 0 && (
          <p className="text-nui-text-muted">{t("widgets.noModules")}</p>
        )}
        {query.data && query.data.length > 0 && (
          <ul className="space-y-1.5">
            {query.data.map((m) => (
              <li key={m.id} className="flex items-center justify-between gap-2">
                <span className="truncate text-nui-text-muted">{m.name.zh || m.id}</span>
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
 * Floating desktop widgets pinned to the top-right edge (docs/design.md):
 * read-only cards the user can pick in Settings → Apps → Widgets, reorder by
 * dragging and collapse/expand from the header. Resource cards share the
 * shell's single resource feed with the resource monitor app.
 */
export function Widgets() {
  const { t } = useTranslation();
  const { widgetOrder, moveWidget } = useWindowStore();
  const { enabledIds, collapsed, setCollapsed } = useWidgetsStore();
  const { openSettings } = useAppActions();
  const dragId = useRef<WidgetId | null>(null);

  // Only widgets toggled on in settings are rendered (docs/design.md).
  const visible = widgetOrder.filter((id) => enabledIds.includes(id));
  const hasResourceWidgets = visible.some(
    (id) => id === "status" || id === "network" || id === "disk_io",
  );
  // Same source as the resource monitor: one shared polling feed.
  useResourceFeed(hasResourceWidgets && !collapsed);

  if (visible.length === 0) return null;

  function render(id: WidgetId) {
    switch (id) {
      case "status":
        return <StatusWidget />;
      case "network":
        return <NetworkWidget />;
      case "disk_io":
        return <DiskIoWidget />;
      case "space":
        return <SpaceWidget />;
      case "system":
        return <SystemWidget />;
      case "modules":
        return <ModulesWidget />;
    }
  }

  return (
    <aside
      aria-label={t("widgets.status")}
      className={cn(
        "hidden shrink-0 flex-col p-3 pl-0 lg:flex",
        collapsed ? "w-auto items-end" : "w-80",
      )}
    >
      <div className="mb-2 flex w-full items-center justify-end gap-1">
        <div className="nui-glass-strong flex items-center gap-0.5 rounded-full border border-nui-border p-0.5 shadow-nui-card">
          {!collapsed && (
            <button
              type="button"
              aria-label={t("widgets.customize")}
              title={t("widgets.customize")}
              onClick={() => openSettings("apps")}
              className="nui-interactive nui-pressable flex h-7 w-7 items-center justify-center rounded-full text-nui-text-muted hover:bg-[var(--nastra-color-surface-hover)] hover:text-nui-text"
            >
              <Settings2 size={14} strokeWidth={2} />
            </button>
          )}
          <button
            type="button"
            aria-label={collapsed ? t("widgets.expand") : t("widgets.collapse")}
            title={collapsed ? t("widgets.expand") : t("widgets.collapse")}
            aria-expanded={!collapsed}
            onClick={() => setCollapsed(!collapsed)}
            className="nui-interactive nui-pressable flex h-7 w-7 items-center justify-center rounded-full text-nui-text-muted hover:bg-[var(--nastra-color-surface-hover)] hover:text-nui-text"
          >
            {collapsed ? (
              <ChevronLeft size={15} strokeWidth={2} />
            ) : (
              <ChevronRight size={15} strokeWidth={2} />
            )}
          </button>
        </div>
      </div>

      {!collapsed && (
        <div className="flex min-h-0 w-full flex-1 flex-col gap-3 overflow-y-auto overscroll-contain pb-1 pr-0.5">
          {visible.map((id) => (
            <div
              key={id}
              draggable
              className="cursor-grab active:cursor-grabbing"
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
        </div>
      )}
    </aside>
  );
}
