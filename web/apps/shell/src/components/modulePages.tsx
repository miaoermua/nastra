import { Component, lazy, Suspense, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ApiError, useApiClient, type SystemInfo } from "@nastra/api";
import { Card, CardBody } from "@nastra/ui";
import type { ModuleKey } from "../stores/persist";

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

export function isModuleKey(value: string | undefined): value is ModuleKey {
  return value === "dashboard" || value === "services" || value === "logs" || value === "files" || value === "settings";
}

/** One crashed module must not take the desktop down with it. */
export class ModuleErrorBoundary extends Component<
  { children: ReactNode },
  { failed: boolean }
> {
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
        {systemQuery.isPending && (
          <p className="text-sm text-zinc-500">{t("dashboard.loading")}</p>
        )}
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

/** Page element for one module window. `section` pins the settings section. */
export function modulePage(key: ModuleKey, section?: string): ReactNode {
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
      return <SettingsPage section={section} />;
  }
}

/** Lazy fallback while a module chunk loads. */
export function ModuleFallback() {
  const { t } = useTranslation();
  return <p className="text-sm text-zinc-500">{t("dashboard.loading")}</p>;
}
