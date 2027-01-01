import { useSyncExternalStore } from "react";

/** Sidebar views for the logs window (docs/design.md "日志"). */
export const LOGS_VIEWS = ["all", "kernel", "warning", "error", "critical"] as const;
export type LogsView = (typeof LOGS_VIEWS)[number];

let currentView: LogsView = "all";
const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function getSnapshot(): LogsView {
  return currentView;
}

export function setLogsView(view: LogsView): void {
  if (view === currentView) return;
  currentView = view;
  for (const listener of listeners) listener();
}

/** Current sidebar view shared by LogsNav (window chrome) and LogsPage. */
export function useLogsView(): LogsView {
  return useSyncExternalStore(subscribe, getSnapshot, () => "all");
}
