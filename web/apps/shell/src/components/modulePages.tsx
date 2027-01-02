import { Component, lazy, Suspense, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ErrorState, LoadingState } from "@nastra/ui";
import type { ModuleKey } from "../stores/persist";
import { WelcomePage } from "./Welcome";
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
    value === "welcome" ||
    value === "monitor" ||
    value === "services" ||
    value === "logs" ||
    value === "files" ||
    value === "settings"
  );
}

function ModuleLoadError({ error, onRetry }: { error: Error | null; onRetry: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="p-4">
      <ErrorState title={t("error.moduleLoad")} detail={error?.message} onRetry={onRetry} />
    </div>
  );
}

/** One crashed module must not take the desktop down with it. */
export class ModuleErrorBoundary extends Component<
  { children: ReactNode },
  { failed: boolean; error: Error | null; attempt: number }
> {
  state = { failed: false, error: null as Error | null, attempt: 0 };

  static getDerivedStateFromError(error: Error) {
    return { failed: true, error };
  }

  render() {
    if (this.state.failed) {
      return (
        <ModuleLoadError
          error={this.state.error}
          onRetry={() =>
            this.setState((state) => ({ failed: false, error: null, attempt: state.attempt + 1 }))
          }
        />
      );
    }
    return <div key={this.state.attempt} className="contents">{this.props.children}</div>;
  }
}

/** Page element for one app window. `section` pins the settings section. */
export function modulePage(key: ModuleKey, section?: string): ReactNode {
  switch (key) {
    case "welcome":
      return <WelcomePage />;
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

/** Lazy fallback while a module chunk loads: spinner + label centred in the panel. */
export function ModuleFallback() {
  return (
    <div className="flex h-full min-h-0 items-center justify-center p-2">
      <LoadingState />
    </div>
  );
}
