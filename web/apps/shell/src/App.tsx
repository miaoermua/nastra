import { Component, lazy, Suspense, useEffect, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  BrowserRouter,
  Navigate,
  Outlet,
  Route,
  Routes,
  useNavigate,
  useParams,
} from "react-router-dom";
import { Minus, X } from "lucide-react";
import { ApiError, useApiClient, type SystemInfo } from "@nastra/api";
import { Card, CardBody } from "@nastra/ui";
import { Sidebar } from "./components/Sidebar";
import { Desktop } from "./components/Desktop";
import { DesktopWallpaper } from "./components/DesktopWallpaper";
import { Taskbar } from "./components/Taskbar";
import { ResourceMonitor } from "./components/ResourceMonitor";
import { LoginPage } from "./components/LoginPage";
import { NotificationBell } from "./components/NotificationBell";
import { MODULE_ICONS } from "./components/moduleIcons";
import { useWindowStore, type ModuleKey } from "./store";

// Modules load on demand: the shell paints first, each module arrives as its
// own chunk, and one failing module never blocks the desktop (docs/web.md).
const ServicesPage = lazy(() =>
  import("@nastra/services").then((m) => ({ default: m.ServicesPage })),
);
const LogsPage = lazy(() => import("@nastra/logs").then((m) => ({ default: m.LogsPage })));
const FilesPage = lazy(() => import("@nastra/files").then((m) => ({ default: m.FilesPage })));
const SettingsPage = lazy(() =>
  import("@nastra/settings").then((m) => ({ default: m.SettingsPage })),
);

const MODULE_KEYS: ModuleKey[] = ["dashboard", "services", "logs", "files", "settings"];

function isModuleKey(value: string): value is ModuleKey {
  return (MODULE_KEYS as string[]).includes(value);
}

/** One crashed module must not take the desktop down with it. */
class ModuleErrorBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    if (this.state.failed) {
      return <p className="p-4 text-sm text-red-600">module failed to load</p>;
    }
    return this.props.children;
  }
}

function formatUptime(seconds: number): string {
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  return d > 0 ? `${d}d ${h}h` : `${h}h ${m}m`;
}

/** Shell-owned dashboard, not a module: it only reads GET /api/v1/system. */
function DashboardPage() {
  const { t } = useTranslation();
  const api = useApiClient();
  const systemQuery = useQuery({
    queryKey: ["system"],
    queryFn: ({ signal }) => api.get<SystemInfo>("/api/v1/system", undefined, signal),
  });

  const rows: Array<[string, string]> = systemQuery.data
    ? [
        [t("dashboard.hostname"), systemQuery.data.hostname],
        [t("dashboard.distribution"), systemQuery.data.distro],
        [t("dashboard.kernel"), systemQuery.data.kernel],
        [t("dashboard.uptime"), formatUptime(systemQuery.data.uptime_seconds)],
      ]
    : [];

  return (
    <Card className="max-w-xl">
      <CardBody>
        {systemQuery.isPending && <p className="text-sm text-zinc-500">{t("dashboard.loading")}</p>}
        {systemQuery.isError && (
          <p className="text-sm text-red-600">
            {(systemQuery.error as ApiError).code}: {(systemQuery.error as ApiError).message}
          </p>
        )}
        {systemQuery.data && (
          <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-2 text-sm">
            {rows.map(([label, value]) => (
              <div key={label} className="contents">
                <dt className="text-zinc-500">{label}</dt>
                <dd className="font-mono">{value}</dd>
              </div>
            ))}
          </dl>
        )}
      </CardBody>
    </Card>
  );
}

function modulePage(key: ModuleKey): ReactNode {
  switch (key) {
    case "dashboard":
      return <DashboardPage />;
    case "services":
      return <ServicesPage />;
    case "logs":
      return <LogsPage />;
    case "files":
      return <FilesPage />;
    case "settings":
      return <SettingsPage />;
  }
}

/**
 * Docked window with a title bar (docs/design.md), or the desktop when the
 * window is closed or minimized. The URL stays the single source of truth:
 * closing keeps the URL, refresh reopens the window.
 */
function WindowLayer() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const params = useParams<{ module: string }>();
  const { windows, openWindow, minimizeWindow, closeWindow } = useWindowStore();
  const key = isModuleKey(params.module ?? "") ? (params.module as ModuleKey) : "dashboard";

  // Direct URLs (/app/logs) must open the window too (docs/web.md).
  useEffect(() => {
    openWindow(key, t(`nav.${key}`));
  }, [key, openWindow, t]);

  const win = windows.find((w) => w.key === key);
  if (!win || win.minimized) return <Desktop />;

  const Icon = MODULE_ICONS[key];

  function close() {
    closeWindow(key);
    const remaining = windows.filter((w) => w.key !== key);
    const next = remaining.at(-1);
    if (next) navigate(`/app/${next.key}`);
    // Last window closed: stay on the URL, the desktop shows through.
  }

  return (
    <div className="flex h-full flex-col bg-white dark:bg-zinc-950">
      <div className="flex h-9 shrink-0 items-center gap-2 border-b border-zinc-200 px-3 dark:border-zinc-800">
        <Icon size={16} strokeWidth={2} className="text-zinc-500" />
        <span className="flex-1 truncate text-xs font-medium">{win.title}</span>
        <button
          type="button"
          aria-label={t("taskbar.minimize")}
          onClick={() => minimizeWindow(key)}
          className="text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
        >
          <Minus size={14} strokeWidth={2} />
        </button>
        <button
          type="button"
          aria-label={t("taskbar.close")}
          onClick={close}
          className="text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
        >
          <X size={14} strokeWidth={2} />
        </button>
      </div>
      <div className="flex-1 overflow-auto p-3">
        <ModuleErrorBoundary>
          <Suspense
            fallback={<p className="text-sm text-zinc-500">{t("dashboard.loading")}</p>}
          >
            {modulePage(key)}
          </Suspense>
        </ModuleErrorBoundary>
      </div>
    </div>
  );
}

/** Desktop chrome shared by every /app route; the routed page renders in <Outlet />. */
function ShellLayout() {
  const { resourceMonitorOpen } = useWindowStore();

  return (
    <div className="relative h-full">
      {/* Bottom-most layer: the wallpaper (docs/design.md "壁纸与桌面装饰"). */}
      <DesktopWallpaper />
      <div className="relative z-10 flex h-full flex-col">
        <div className="flex min-w-0 flex-1">
          <Sidebar />
          <div className="flex min-w-0 flex-1 flex-col">
            <header className="flex h-9 shrink-0 items-center justify-end border-b border-zinc-200 px-2 dark:border-zinc-800">
              <NotificationBell />
            </header>
            <main className="min-w-0 flex-1 overflow-hidden">
              <Outlet />
            </main>
          </div>
        </div>
        <Taskbar />
        {resourceMonitorOpen && <ResourceMonitor />}
      </div>
    </div>
  );
}

export default function App() {
  return (
    <BrowserRouter>
      <Routes>
        <Route path="/login" element={<LoginPage />} />
        <Route element={<ShellLayout />}>
          <Route path="/" element={<Navigate to="/app/dashboard" replace />} />
          <Route path="/app/:module/:section?" element={<WindowLayer />} />
          <Route path="*" element={<Navigate to="/app/dashboard" replace />} />
        </Route>
      </Routes>
    </BrowserRouter>
  );
}