import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import { Badge, Button, Card, CardHeader, type BadgeTone } from "@nastra/ui";
import type { Job, JobStatus } from "@nastra/api";
import { useWindowStore } from "../store";
import { MODULE_ICONS } from "./moduleIcons";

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

/** Side panel listing open windows and jobs, not processes (docs/design.md). */
export function TaskManager({ jobs = PLACEHOLDER_JOBS }: { jobs?: Job[] }) {
  const { t } = useTranslation();
  const { windows, activeKey, closeWindow, setTaskManagerOpen } = useWindowStore();

  return (
    <div className="absolute inset-0 z-40 flex justify-end bg-black/20" onClick={() => setTaskManagerOpen(false)}>
      <Card
        className="flex h-full w-96 max-w-full flex-col rounded-none border-y-0 border-r-0"
        onClick={(event) => event.stopPropagation()}
      >
        <CardHeader>
          <h2 className="text-sm font-semibold">{t("taskmanager.title")}</h2>
          <button
            type="button"
            aria-label={t("taskmanager.close")}
            onClick={() => setTaskManagerOpen(false)}
            className="text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
          >
            <X size={16} strokeWidth={2} />
          </button>
        </CardHeader>
        <div className="flex-1 overflow-auto p-3">
          <h3 className="mb-2 text-xs font-medium text-zinc-500">{t("taskmanager.windows")}</h3>
          {windows.length === 0 && (
            <p className="mb-4 text-xs text-zinc-500">{t("taskmanager.noWindows")}</p>
          )}
          <ul className="mb-4 space-y-1">
            {windows.map((win) => {
              const Icon = MODULE_ICONS[win.key];
              return (
                <li key={win.key} className="flex items-center gap-2 text-xs">
                  <Icon size={16} strokeWidth={2} className="text-zinc-500" />
                  <span className="flex-1 truncate">{win.title}</span>
                  {win.minimized && <Badge tone="muted">{t("taskmanager.minimized")}</Badge>}
                  {activeKey === win.key && !win.minimized && (
                    <Badge tone="default">{t("taskmanager.active")}</Badge>
                  )}
                  <Button size="sm" variant="ghost" onClick={() => closeWindow(win.key)}>
                    {t("taskbar.close")}
                  </Button>
                </li>
              );
            })}
          </ul>

          <h3 className="mb-2 text-xs font-medium text-zinc-500">{t("taskmanager.jobs")}</h3>
          {jobs.length === 0 && <p className="text-xs text-zinc-500">{t("taskmanager.noJobs")}</p>}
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
          <p className="mt-3 text-[10px] text-zinc-400">{t("taskmanager.placeholderNote")}</p>
        </div>
      </Card>
    </div>
  );
}