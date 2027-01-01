import { Component, lazy, Suspense, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { ModuleKey } from "../stores/persist";
import { QuickStartPage } from "./QuickStart";
import { MonitorPage } from "./ResourceMonitor";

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
  return (
    value === "quickstart" ||
    value === "monitor" ||
    value === "services" ||
    value === "logs" ||
    value === "files" ||
    value === "settings"
  );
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

/** Page element for one app window. `section` pins the settings section. */
export function modulePage(key: ModuleKey, section?: string): ReactNode {
  switch (key) {
    case "quickstart":
      return <QuickStartPage />;
    case "monitor":
      return <MonitorPage />;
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
  return <p className="text-sm text-zinc-500">{t("settings.common.loading")}</p>;
}
