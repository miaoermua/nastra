import { useEffect, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Activity, Cpu, MemoryStick, Rocket, Search } from "lucide-react";
import { useApiClient, type SystemResources } from "@nastra/api";
import { useBreakpoint } from "../hooks/useBreakpoint";
import { useLauncherStore } from "../stores/useLauncherStore";
import { useShellStore } from "../stores/useShellStore";
import { useTopBarStore } from "../stores/useTopBarStore";
import { NotificationBell } from "./NotificationBell";
import { UserMenu } from "./UserMenu";

const RESOURCE_POLL_MS = 5000;

function percent(value: number): string {
  return `${Math.round(value)}%`;
}

/** CPU / memory capsule with a small popover (docs/design.md "顶部栏"). */
function ResourceCapsule() {
  const { t } = useTranslation();
  const api = useApiClient();
  const { resourcePopoverOpen: open, setResourcePopoverOpen } = useTopBarStore();
  const setResourceMonitorOpen = useShellStore((state) => state.setResourceMonitorOpen);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const [anchor, setAnchor] = useState<{ right: number; bottom: number } | null>(null);

  // Portalled to <body>: the top bar uses backdrop-filter, which would
  // otherwise become the containing block for the fixed overlay/popover.
  const popoverStyle: CSSProperties = {
    position: "fixed",
    right: Math.max(8, window.innerWidth - (anchor?.right ?? window.innerWidth)),
    top: (anchor?.bottom ?? 40) + 6,
  };

  const query = useQuery({
    queryKey: ["resources", "capsule"],
    queryFn: ({ signal }) =>
      api.get<SystemResources>("/api/v1/system/resources", undefined, signal),
    refetchInterval: RESOURCE_POLL_MS,
    retry: 0,
  });

  useEffect(() => {
    if (!open) return;
    function onKey(event: KeyboardEvent): void {
      if (event.key === "Escape") setResourcePopoverOpen(false);
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, setResourcePopoverOpen]);

  const data = query.data;
  const memoryPercent =
    data && data.memory.total_bytes > 0
      ? (data.memory.used_bytes / data.memory.total_bytes) * 100
      : null;
  const label = data
    ? `CPU ${percent(data.cpu.total_percent)} · MEM ${memoryPercent === null ? "—" : percent(memoryPercent)}`
    : t("topbar.resourceUnavailable");

  return (
    <div className="relative">
      <button
        ref={triggerRef}
        type="button"
        data-topbar-resource
        aria-label={t("topbar.resource")}
        aria-expanded={open}
        title={label}
        onClick={() => {
          if (!open && triggerRef.current) {
            const rect = triggerRef.current.getBoundingClientRect();
            setAnchor({ right: rect.right, bottom: rect.bottom });
          }
          setResourcePopoverOpen(!open);
        }}
        className="flex h-6 items-center gap-1 rounded-full border border-black/10 bg-white/60 px-2.5 font-mono text-[10px] text-zinc-600 transition-colors hover:bg-white/80 dark:border-white/10 dark:bg-white/5 dark:text-zinc-300 dark:hover:bg-white/10"
      >
        {label}
      </button>

      {open &&
        createPortal(
          <>
            <div className="fixed inset-0 z-40" onClick={() => setResourcePopoverOpen(false)} />
            <div
              role="dialog"
              aria-label={t("topbar.resource")}
              style={popoverStyle}
              className="z-50 w-64 rounded-xl border border-black/10 bg-white/95 p-3 text-xs shadow-2xl backdrop-blur-xl dark:border-white/10 dark:bg-zinc-900/95"
            >
            {query.isPending && <p className="text-zinc-500">{t("topbar.loading")}</p>}
            {query.isError && !data && (
              <p className="text-zinc-500">{t("topbar.resourceUnavailable")}</p>
            )}
            {data && (
              <dl className="space-y-1.5">
                <div className="flex items-center gap-2">
                  <Cpu size={13} className="text-sky-500" />
                  <dt className="flex-1 text-zinc-500">{t("topbar.cpu")}</dt>
                  <dd className="font-mono">{percent(data.cpu.total_percent)}</dd>
                </div>
                <div className="flex items-center gap-2">
                  <MemoryStick size={13} className="text-emerald-500" />
                  <dt className="flex-1 text-zinc-500">{t("topbar.memory")}</dt>
                  <dd className="font-mono">
                    {memoryPercent === null ? "—" : percent(memoryPercent)}
                  </dd>
                </div>
                <div className="flex items-center gap-2">
                  <Activity size={13} className="text-zinc-400" />
                  <dt className="flex-1 text-zinc-500">{t("resourcemonitor.load")}</dt>
                  <dd className="font-mono">
                    {data.load_average.map((value) => value.toFixed(2)).join(" / ")}
                  </dd>
                </div>
              </dl>
            )}
            <div className="mt-3 flex gap-1.5">
              <button
                type="button"
                onClick={() => {
                  setResourcePopoverOpen(false);
                  setResourceMonitorOpen(true);
                }}
                className="flex-1 rounded-lg bg-zinc-900 px-2 py-1.5 text-[11px] font-medium text-zinc-50 hover:bg-zinc-800 dark:bg-zinc-50 dark:text-zinc-900 dark:hover:bg-zinc-200"
              >
                {t("topbar.openMonitor")}
              </button>
            </div>
          </div>
          </>,
          document.body,
        )}
    </div>
  );
}

/**
 * macOS-style 34px top bar (docs/design.md "顶部栏"), left to right:
 * 顶 1 launcher button (Launchpad) · 顶 2 global search / ⌘K pill · …
 * right side: resource capsule and user menu. On mobile the launcher and
 * search stay, the resource capsule hides and the notification bell moves
 * from the taskbar footer into the top bar.
 */
export function TopBar() {
  const { t } = useTranslation();
  const breakpoint = useBreakpoint();
  const toggleLauncher = useLauncherStore((state) => state.toggleLauncher);
  const mobile = breakpoint === "mobile";

  return (
    <header
      aria-label={t("topbar.label")}
      className="relative z-20 flex h-[34px] shrink-0 items-center gap-2 border-b border-black/[0.06] bg-white/[0.72] px-2.5 text-[11px] backdrop-blur-[12px] dark:border-white/10 dark:bg-zinc-900/[0.72]"
    >
      {/* 顶 1：启动台 */}
      <button
        type="button"
        data-topbar-launcher
        onClick={toggleLauncher}
        aria-label={t("taskbar.launcher")}
        title={t("taskbar.launcher")}
        className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full border border-black/10 bg-white/60 text-zinc-600 transition-colors hover:bg-white/90 dark:border-white/10 dark:bg-white/5 dark:text-zinc-300 dark:hover:bg-white/10"
      >
        <Rocket size={12} strokeWidth={2} />
      </button>

      {/* 顶 2：全局搜索 / ⌘K */}
      <button
        type="button"
        data-topbar-search
        onClick={toggleLauncher}
        aria-label={t("topbar.searchPlaceholder")}
        className="flex h-6 min-w-0 flex-1 items-center gap-2 rounded-full border border-black/10 bg-black/[0.04] px-3 text-[11px] text-zinc-500 transition-colors hover:bg-black/[0.07] sm:max-w-sm dark:border-white/10 dark:bg-white/5 dark:text-zinc-400 dark:hover:bg-white/[0.08]"
      >
        <Search size={12} strokeWidth={2} />
        <span className="min-w-0 flex-1 truncate text-left">
          {t("topbar.searchPlaceholder")}
        </span>
        {!mobile && (
          <kbd className="shrink-0 rounded border border-black/10 px-1 font-mono text-[9px] dark:border-white/15">
            {t("topbar.searchShortcut")}
          </kbd>
        )}
      </button>

      <div className="flex-1" />

      <div className="flex shrink-0 items-center justify-end gap-1.5">
        {!mobile && <ResourceCapsule />}
        {mobile && <NotificationBell />}
        <UserMenu />
      </div>
    </header>
  );
}
