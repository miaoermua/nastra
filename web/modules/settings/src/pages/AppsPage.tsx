import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  Activity,
  Blocks,
  Folder,
  ScrollText,
  Server,
  Settings,
  type LucideIcon,
} from "lucide-react";
import { useApiClient, type ModuleState, type ModuleSummary } from "@nastra/api";
import { Badge, Button, Switch, toast, type BadgeTone } from "@nastra/ui";
import { WIDGET_IDS, useSettingsStore, useWidgetsStore } from "../store";
import { Empty, Row, Section, Table, Unavailable } from "../ui";

const STATE_TONES: Record<ModuleState, BadgeTone> = {
  active: "success",
  external: "default",
  degraded: "warning",
  disabled: "muted",
  unavailable: "danger",
};

/** Apps owned by the shell itself; they have no module entry to toggle. */
export const BUILTIN_APPS = ["monitor", "services", "logs", "files", "settings"] as const;

/** Fallback glyphs, mirroring the shell's module icons (docs/design.md). */
const APP_ICONS: Record<string, LucideIcon> = {
  monitor: Activity,
  services: Server,
  logs: ScrollText,
  files: Folder,
  settings: Settings,
};

const PREVIEW_SIZE = 32;

/** A module is on when the server reports it running (docs/api.md). */
export function moduleEnabled(module: ModuleSummary): boolean {
  return module.state === "active" || module.state === "degraded" || module.state === "external";
}

/**
 * Icon preview: the custom URL when one is stored and loads, otherwise the
 * built-in lucide glyph (docs/design.md "桌面快捷方式").
 */
function AppIconPreview({ appId }: { appId: string }) {
  const customIcon = useSettingsStore((state) => state.desktop.customIcons[appId]);
  const [failed, setFailed] = useState(false);

  useEffect(() => setFailed(false), [customIcon]);

  if (customIcon && !failed) {
    return (
      <img
        src={customIcon}
        width={PREVIEW_SIZE}
        height={PREVIEW_SIZE}
        alt=""
        className="h-8 w-8 shrink-0 rounded object-contain"
        onError={() => setFailed(true)}
      />
    );
  }
  const Fallback = APP_ICONS[appId] ?? Blocks;
  return <Fallback size={PREVIEW_SIZE} strokeWidth={1.5} className="shrink-0 text-zinc-500" />;
}

interface ShortcutRow {
  id: string;
  label: string;
  module?: ModuleSummary;
}

function ShortcutRowView({
  row,
  modulePending,
  onToggleModule,
}: {
  row: ShortcutRow;
  modulePending: boolean;
  onToggleModule: (id: string, enabled: boolean) => void;
}) {
  const { t } = useTranslation();
  const customIcon = useSettingsStore((state) => state.desktop.customIcons[row.id]);
  const setCustomIcon = useSettingsStore((state) => state.setCustomIcon);

  const enabled = row.module ? moduleEnabled(row.module) : true;
  const toggleDisabled =
    modulePending || !row.module || row.module.state === "unavailable";

  return (
    <li className="flex flex-wrap items-center gap-2 text-xs">
      <AppIconPreview appId={row.id} />
      <span className="w-28 shrink-0 truncate font-medium">{row.label}</span>
      <input
        type="url"
        inputMode="url"
        value={customIcon ?? ""}
        onChange={(event) => setCustomIcon(row.id, event.target.value)}
        placeholder={t("settings.apps.iconUrlPlaceholder")}
        aria-label={t("settings.apps.iconUrlLabel", { name: row.label })}
        className="h-8 min-w-0 flex-1 rounded-md border border-zinc-200 bg-transparent px-2 text-xs outline-none focus:border-zinc-400 dark:border-zinc-700"
      />
      <Button
        size="sm"
        variant="ghost"
        disabled={!customIcon}
        onClick={() => setCustomIcon(row.id, null)}
      >
        {t("settings.common.reset")}
      </Button>
      <Switch
        checked={enabled}
        disabled={toggleDisabled}
        label={
          row.module
            ? t("settings.apps.toggleModule", { name: row.label })
            : t("settings.apps.toggleApp", { name: row.label })
        }
        onChange={(next) => {
          if (row.module) onToggleModule(row.id, next);
        }}
      />
    </li>
  );
}

/** Per-widget switches; persisted to settings.widgets.enabled[]. */
function WidgetsPanel() {
  const { t } = useTranslation();
  const { enabledIds, toggle } = useWidgetsStore();

  return (
    <Section title={t("settings.apps.widgets")} description={t("settings.apps.widgetsHint")}>
      <ul className="space-y-1.5 text-xs">
        {WIDGET_IDS.map((id) => (
          <li key={id} className="flex items-center gap-2">
            <span className="flex-1">{t(`widgets.${id}`)}</span>
            <Switch
              checked={enabledIds.includes(id)}
              label={t("settings.apps.toggleWidget", { name: t(`widgets.${id}`) })}
              onChange={() => toggle(id)}
            />
          </li>
        ))}
      </ul>
    </Section>
  );
}

/** 应用: module switches, desktop shortcuts, widgets and external services. */
export default function AppsPage() {
  const { t } = useTranslation();
  const api = useApiClient();
  const queryClient = useQueryClient();

  const modulesQuery = useQuery({
    queryKey: ["modules"],
    queryFn: ({ signal }) => api.get<ModuleSummary[]>("/api/v1/modules", undefined, signal),
    retry: 0,
  });

  const toggleModule = useMutation({
    mutationFn: ({ id, enabled }: { id: string; enabled: boolean }) =>
      api.patch<ModuleSummary>(`/api/v1/modules/${id}`, { enabled }),
    onSuccess: () => toast.success(t("toast.success")),
    onError: (error) => toast.error(`${t("toast.failed")}: ${error.message}`),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["modules"] }),
  });

  const modules = modulesQuery.data ?? [];
  const external = modules.filter((module) => module.state === "external");

  const shortcutRows: ShortcutRow[] = [
    ...BUILTIN_APPS.map((id) => ({
      id,
      label: t(`nav.${id}`),
      module: modules.find((module) => module.id === id),
    })),
    ...external
      .filter((module) => !(BUILTIN_APPS as readonly string[]).includes(module.id))
      .map((module) => ({
        id: module.id,
        label: module.name.zh || module.id,
        module,
      })),
  ];

  function toggleModuleById(id: string, enabled: boolean): void {
    toggleModule.mutate({ id, enabled });
  }

  return (
    <>
      <h2 className="text-sm font-semibold">{t("settings.apps.title")}</h2>

      <Section title={t("settings.apps.modules")} description={t("settings.apps.modulesHint")}>
        {modulesQuery.isPending && (
          <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>
        )}
        {modulesQuery.isError && <Unavailable error={modulesQuery.error} />}
        {modulesQuery.data && modules.length === 0 && <Empty />}
        {modules.length > 0 && (
          <ul className="space-y-1.5 text-xs">
            {modules.map((module) => {
              const enabled = moduleEnabled(module);
              return (
                <li key={module.id} className="flex items-center gap-2">
                  <span className="min-w-0 flex-1 truncate">
                    {module.name.zh || module.id}
                    <span className="ml-1.5 font-mono text-[10px] text-zinc-400">
                      {module.version}
                    </span>
                  </span>
                  <Badge tone={STATE_TONES[module.state]}>{module.state}</Badge>
                  <Switch
                    checked={enabled}
                    disabled={toggleModule.isPending || module.state === "unavailable"}
                    label={t("settings.apps.toggleModule", {
                      name: module.name.zh || module.id,
                    })}
                    onChange={(next) => toggleModule.mutate({ id: module.id, enabled: next })}
                  />
                </li>
              );
            })}
          </ul>
        )}
      </Section>

      <Section title={t("settings.apps.shortcuts")} description={t("settings.apps.shortcutsHint")}>
        <ul className="space-y-2">
          {shortcutRows.map((row) => (
            <ShortcutRowView
              key={row.id}
              row={row}
              modulePending={toggleModule.isPending}
              onToggleModule={toggleModuleById}
            />
          ))}
        </ul>
      </Section>

      <WidgetsPanel />

      <Section title={t("settings.apps.external")} description={t("settings.apps.externalHint")}>
        {modulesQuery.isPending && (
          <p className="text-xs text-zinc-500">{t("settings.common.loading")}</p>
        )}
        {modulesQuery.data && external.length === 0 && <Empty />}
        {external.length > 0 && (
          <Table head={[t("settings.apps.col.service"), t("settings.apps.col.state")]}>
            {external.map((service) => (
              <Row key={service.id}>
                <td className="font-medium">{service.name.zh || service.id}</td>
                <td>
                  <Badge tone={STATE_TONES[service.state]}>{service.state}</Badge>
                </td>
              </Row>
            ))}
          </Table>
        )}
      </Section>
    </>
  );
}
