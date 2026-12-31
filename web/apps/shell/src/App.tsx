import { Component, lazy, Suspense, useEffect, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  BrowserRouter,
  Navigate,
  Route,
  Routes,
  useLocation,
  useNavigate,
  useParams,
} from "react-router-dom";
import { ApiError, useApiClient, type SystemInfo } from "@nastra/api";
import { Card, CardBody } from "@nastra/ui";
import { Sidebar } from "./components/Sidebar";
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
        [t("dashboard.distribution"), systemQuery.data.distribution],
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

function WindowChips(): ReactNode {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const location = useLocation();
  const { windows, activeKey, closeWindow, setActive } = useWindowStore();

  function close(key: ModuleKey) {
    const remaining = windows.filter((w) => w.key !== key);
    const nextKey = activeKey === key ? (remaining.at(-1)?.key ?? "dashboard") : null;
    closeWindow(key);
    if (location.pathname === `/app/${key}`) {
      navigate(nextKey ? `/app/${nextKey}` : "/app/dashboard");
    }
  }

  if (windows.length === 0) return null;
  return (
    <div className="flex gap-1 border-b border-zinc-200 px-2 py-1 dark:border-zinc-800">
      {windows.map((w) => (
        <div
          key={w.key}
          className={
            "flex items-center gap-1 rounded-md px-2 py-0.5 text-xs " +
            (activeKey === w.key
              ? "bg-zinc-200 dark:bg-zinc-700"
              : "text-zinc-500 hover:bg-zinc-100 dark:hover:bg-zinc-800")
          }
        >
          <button
            type="button"
            onClick={() => {
              setActive(w.key);
              navigate(`/app/${w.key}`);
            }}
          >
            {w.title}
          </button>
          <button
            type="button"
            aria-label={`${t("window.close")} ${w.title}`}
            onClick={() => close(w.key)}
            className="text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
          >
            ×
          </button>
        </div>
      ))}
    </div>
  );
}

/** Renders the page for the current route and keeps its window open. */
function Main() {
  const { t } = useTranslation();
  const params = useParams<{ module: string }>();
  const { openWindow } = useWindowStore();
  const key = isModuleKey(params.module ?? "") ? (params.module as ModuleKey) : "dashboard";

  // Direct URLs (/app/logs) must open the window too (docs/web.md).
  useEffect(() => {
    openWindow(key, t(`nav.${key}`));
  }, [key, openWindow, t]);

  let page: ReactNode;
  switch (key) {
    case "dashboard":
      page = <DashboardPage />;
      break;
    case "services":
      page = <ServicesPage />;
      break;
    case "logs":
      page = <LogsPage />;
      break;
    case "files":
      page = <FilesPage />;
      break;
    case "settings":
      page = <SettingsPage />;
      break;
  }

  return (
    <main className="flex-1 overflow-auto p-3">
      <ModuleErrorBoundary>
        <Suspense fallback={<p className="text-sm text-zinc-500">{t("dashboard.loading")}</p>}>
          <div className="h-full">{page}</div>
        </Suspense>
      </ModuleErrorBoundary>
    </main>
  );
}

export default function App() {
  return (
    <BrowserRouter>
      <div className="flex h-full">
        <Sidebar />
        <div className="flex min-w-0 flex-1 flex-col">
          <WindowChips />
          <Routes>
            <Route path="/" element={<Navigate to="/app/dashboard" replace />} />
            <Route path="/app/:module" element={<Main />} />
            <Route path="*" element={<Navigate to="/app/dashboard" replace />} />
          </Routes>
        </div>
      </div>
    </BrowserRouter>
  );
}