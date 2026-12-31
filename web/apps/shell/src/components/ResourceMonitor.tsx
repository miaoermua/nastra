import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Activity,
  ChevronDown,
  ChevronRight,
  Cpu,
  MemoryStick,
  Search,
  X,
} from "lucide-react";
import { Badge, Button, Card, CardBody, CardHeader, type BadgeTone } from "@nastra/ui";
import {
  ApiError,
  useApiClient,
  type Job,
  type JobStatus,
  type ResourceProcess,
  type SystemResources,
} from "@nastra/api";
import { useResourcesStore, useWindowStore, type ResourceSample } from "../store";
import { AppIcon } from "./AppIcon";

/** Poll interval for GET /api/v1/system/resources (docs/design.md). */
export const RESOURCE_POLL_INTERVAL_MS = 2000;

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

/**
 * Poll GET /api/v1/system/resources while the panel is open. The timer and
 * the abort controller are released when the panel closes (docs/web.md).
 */
function useResourcePolling(active: boolean) {
  const api = useApiClient();
  const push = useResourcesStore((state) => state.push);
  const setError = useResourcesStore((state) => state.setError);

  useEffect(() => {
    if (!active) return;
    const controller = new AbortController();
    let timer: number | undefined;
    let stopped = false;

    async function poll(): Promise<void> {
      try {
        const snapshot = await api.get<SystemResources>(
          "/api/v1/system/resources",
          undefined,
          controller.signal,
        );
        if (!stopped) push(snapshot);
      } catch (error) {
        if (stopped) return;
        if (error instanceof ApiError) setError(`${error.code}: ${error.message}`);
        else setError(String(error));
      } finally {
        if (!stopped) timer = window.setTimeout(() => void poll(), RESOURCE_POLL_INTERVAL_MS);
      }
    }

    void poll();
    return () => {
      stopped = true;
      controller.abort();
      if (timer !== undefined) window.clearTimeout(timer);
    };
  }, [active, api, push, setError]);
}

function latestSample(history: ResourceSample[], key: "cpu_percent" | "memory_percent"): number {
  return history.at(-1)?.[key] ?? 0;
}

function ResourcesTab() {
  const { t } = useTranslation();
  const latest = useResourcesStore((state) => state.latest);
  const history = useResourcesStore((state) => state.history);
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

  const cpuValues = history.map((sample) => sample.cpu_percent);
  const memoryValues = history.map((sample) => sample.memory_percent);
  const memory = latest?.memory;

  return (
    <div className="flex flex-1 flex-col overflow-hidden">
      <div className="grid grid-cols-2 gap-2 p-3 pb-2">
        <TimeSeriesChart
          label={t("resourcemonitor.cpu")}
          valueLabel={formatPercent(latestSample(history, "cpu_percent"))}
          values={cpuValues}
          strokeClass="stroke-sky-500"
        />
        <TimeSeriesChart
          label={t("resourcemonitor.memory")}
          valueLabel={formatPercent(latestSample(history, "memory_percent"))}
          values={memoryValues}
          strokeClass="stroke-emerald-500"
        />
      </div>
      {memory && latest && (
        <dl className="flex flex-wrap gap-x-4 gap-y-1 px-3 pb-2 text-[11px] text-zinc-500">
          <div className="flex items-center gap-1">
            <MemoryStick size={12} strokeWidth={2} />
            <dt>{t("resourcemonitor.memoryUsed")}</dt>
            <dd className="font-mono text-zinc-700 dark:text-zinc-300">
              {formatBytes(memory.used_bytes)} / {formatBytes(memory.total_bytes)}
            </dd>
          </div>
          <div>
            <dt className="inline">{t("resourcemonitor.load")} </dt>
            <dd className="inline font-mono text-zinc-700 dark:text-zinc-300">
              {latest.load_average.map((value) => value.toFixed(2)).join(" / ")}
            </dd>
          </div>
          <div className="font-mono text-zinc-700 dark:text-zinc-300">
            {t("resourcemonitor.processes", { count: latest.process_count })}
          </div>
        </dl>
      )}

      <div className="flex items-center gap-2 border-t border-zinc-200 px-3 py-2 dark:border-zinc-800">
        <label className="relative flex-1">
          <Search
            size={14}
            strokeWidth={2}
            className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-zinc-400"
          />
          <input
            type="search"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder={t("resourcemonitor.searchPlaceholder")}
            aria-label={t("resourcemonitor.searchPlaceholder")}
            className="h-8 w-full rounded-md border border-zinc-200 bg-transparent pl-7 pr-2 text-xs outline-none focus:border-zinc-400 dark:border-zinc-700 dark:focus:border-zinc-500"
          />
        </label>
        <label className="flex items-center gap-1 text-xs text-zinc-500">
          <span>{t("resourcemonitor.sort.label")}</span>
          <select
            value={sortKey}
            onChange={(event) => setSortKey(event.target.value as ProcessSortKey)}
            aria-label={t("resourcemonitor.sort.label")}
            className="h-8 rounded-md border border-zinc-200 bg-transparent px-1 text-xs dark:border-zinc-700"
          >
            <option value="cpu">{t("resourcemonitor.sort.cpu")}</option>
            <option value="memory">{t("resourcemonitor.sort.memory")}</option>
            <option value="pid">{t("resourcemonitor.sort.pid")}</option>
            <option value="name">{t("resourcemonitor.sort.name")}</option>
          </select>
        </label>
      </div>

      <div className="flex-1 overflow-auto px-3 pb-3">
        {error && !latest && (
          <p className="py-4 text-xs text-red-600">
            {t("resourcemonitor.unavailable")} — {error}
          </p>
        )}
        {!error && !latest && (
          <p className="py-4 text-xs text-zinc-500">{t("resourcemonitor.loading")}</p>
        )}
        {latest && rows.length === 0 && (
          <p className="py-4 text-xs text-zinc-500">{t("resourcemonitor.noProcesses")}</p>
        )}
        {latest && rows.length > 0 && (
          <div className="text-xs">
            <div className="sticky top-0 flex gap-2 bg-white/95 py-1 text-[10px] text-zinc-500 dark:bg-zinc-900/95">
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
                    className="flex items-center gap-2 rounded py-0.5 hover:bg-zinc-100 dark:hover:bg-zinc-800"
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
                          className="shrink-0 text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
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
                      <span className="shrink-0 font-mono text-[10px] text-zinc-400">
                        {proc.pid}
                      </span>
                    </span>
                    <span className="w-16 truncate text-right text-zinc-500">{proc.user}</span>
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
      </div>
    </div>
  );
}

function TasksTab({ jobs }: { jobs: Job[] }) {
  const { t } = useTranslation();
  const { windows, activeKey, closeWindow } = useWindowStore();

  return (
    <div className="flex-1 overflow-auto p-3">
      <h3 className="mb-2 text-xs font-medium text-zinc-500">{t("resourcemonitor.windows")}</h3>
      {windows.length === 0 && (
        <p className="mb-4 text-xs text-zinc-500">{t("resourcemonitor.noWindows")}</p>
      )}
      <ul className="mb-4 space-y-1">
        {windows.map((win) => {
          return (
            <li key={win.key} className="flex items-center gap-2 text-xs">
              <AppIcon
                appId={win.key}
                label={t(`nav.${win.key}`)}
                size={18}
                tile={false}
                className="text-zinc-500"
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
          );
        })}
      </ul>

      <h3 className="mb-2 text-xs font-medium text-zinc-500">{t("resourcemonitor.jobs")}</h3>
      {jobs.length === 0 && <p className="text-xs text-zinc-500">{t("resourcemonitor.noJobs")}</p>}
      <ul className="space-y-1">
        {jobs.map((job) => (
          <li key={job.id} className="flex items-center gap-2 text-xs">
            <Badge tone={STATUS_TONES[job.status]}>{job.status}</Badge>
            <span className="truncate font-mono text-zinc-600 dark:text-zinc-400">
              {job.action} → {job.target}
            </span>
          </li>
        ))}
      </ul>
      <p className="mt-3 text-[10px] text-zinc-400">{t("resourcemonitor.placeholderNote")}</p>
    </div>
  );
}

/**
 * Right-hand panel: time-series charts and the process tree from
 * GET /api/v1/system/resources, plus the open windows/jobs tab
 * (docs/design.md "资源监视器"). Polling stops when the panel closes.
 */
export function ResourceMonitor({ jobs = PLACEHOLDER_JOBS }: { jobs?: Job[] }) {
  const { t } = useTranslation();
  const { setResourceMonitorOpen } = useWindowStore();
  const reset = useResourcesStore((state) => state.reset);
  const [tab, setTab] = useState<"resources" | "tasks">("resources");

  useResourcePolling(true);

  // Drop samples when the panel unmounts so the next open starts a fresh line.
  useEffect(() => reset, [reset]);

  // Esc closes the drawer, same as clicking the backdrop (docs/design.md).
  useEffect(() => {
    function onKey(event: KeyboardEvent): void {
      if (event.key === "Escape") setResourceMonitorOpen(false);
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [setResourceMonitorOpen]);

  const tabs: Array<{ id: "resources" | "tasks"; label: string }> = [
    { id: "resources", label: t("resourcemonitor.tabs.resources") },
    { id: "tasks", label: t("resourcemonitor.tabs.tasks") },
  ];

  return (
    <div
      className="fixed inset-0 z-40 flex justify-end bg-black/20"
      onClick={() => setResourceMonitorOpen(false)}
    >
      <Card
        className="flex h-full w-[42rem] max-w-full flex-col rounded-none border-y-0 border-r-0"
        onClick={(event) => event.stopPropagation()}
      >
        <CardHeader className="gap-3">
          <h2 className="flex items-center gap-1.5 text-sm font-semibold">
            <Activity size={16} strokeWidth={2} className="text-zinc-500" />
            {t("resourcemonitor.title")}
          </h2>
          <div className="flex flex-1 items-center gap-1" role="tablist">
            {tabs.map((entry) => (
              <button
                key={entry.id}
                type="button"
                role="tab"
                aria-selected={tab === entry.id}
                onClick={() => setTab(entry.id)}
                className={
                  "rounded-md px-2 py-1 text-xs " +
                  (tab === entry.id
                    ? "bg-zinc-200 text-zinc-900 dark:bg-zinc-700 dark:text-zinc-100"
                    : "text-zinc-500 hover:bg-zinc-100 dark:hover:bg-zinc-800")
                }
              >
                {entry.id === "resources" ? (
                  <span className="flex items-center gap-1">
                    <Cpu size={12} strokeWidth={2} />
                    {entry.label}
                  </span>
                ) : (
                  entry.label
                )}
              </button>
            ))}
          </div>
          <button
            type="button"
            aria-label={t("resourcemonitor.close")}
            onClick={() => setResourceMonitorOpen(false)}
            className="text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
          >
            <X size={16} strokeWidth={2} />
          </button>
        </CardHeader>
        {tab === "resources" ? <ResourcesTab /> : <TasksTab jobs={jobs} />}
      </Card>
    </div>
  );
}
