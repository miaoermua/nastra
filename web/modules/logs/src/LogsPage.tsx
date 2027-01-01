import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useTranslation } from "react-i18next";
import {
  apiErrorDetail,
  apiErrorTitle,
  subscribeSSE,
  useApiClient,
  type LogEntry,
} from "@nastra/api";
import {
  Badge,
  Button,
  Card,
  CardBody,
  CardHeader,
  EmptyState,
  ErrorState,
  LoadingState,
} from "@nastra/ui";
import { useLogsView } from "./viewState";

/** Hard cap from docs/web.md: the log window keeps at most 5000 lines. */
const MAX_LINES = 5000;

const PRIORITY_LABELS = ["emerg", "alert", "crit", "err", "warning", "notice", "info", "debug"];

/** Priority threshold for each sidebar view (smaller = more severe). */
function viewMaxSeverity(view: ReturnType<typeof useLogsView>): number | null {
  switch (view) {
    case "warning":
      return 4;
    case "error":
      return 3;
    case "critical":
      return 2;
    default:
      return null;
  }
}

function capLines(lines: LogEntry[]): LogEntry[] {
  return lines.length > MAX_LINES ? lines.slice(lines.length - MAX_LINES) : lines;
}

export function LogsPage() {
  const { t } = useTranslation();
  const api = useApiClient();
  const scrollRef = useRef<HTMLDivElement | null>(null);

  // Rendered, capped at MAX_LINES.
  const [lines, setLines] = useState<LogEntry[]>([]);
  // Batched arrivals flushed on animation frames to avoid re-rendering per line.
  const bufferRef = useRef<LogEntry[]>([]);
  const frameRef = useRef<number | null>(null);
  // Lines that arrived while the user scrolled away (paused view).
  const pausedRef = useRef<LogEntry[]>([]);
  const [pausedCount, setPausedCount] = useState(0);
  const [following, setFollowing] = useState(true);
  const followingRef = useRef(true);
  followingRef.current = following;
  const [connected, setConnected] = useState(false);
  const [backlogState, setBacklogState] = useState<"loading" | "ready" | "error">("loading");
  const [backlogError, setBacklogError] = useState<unknown>(null);
  const [reloadKey, setReloadKey] = useState(0);

  // Filters. The sidebar switches the view (all / kernel / severity preset);
  // the unit input refines it. Entries are filtered client-side for the
  // loaded window (docs/config, docs/design.md).
  const view = useLogsView();
  const [unitFilter, setUnitFilter] = useState("");
  const kernelOnly = view === "kernel";
  const maxSeverity = viewMaxSeverity(view);

  /** Kernel messages carry no unit (protocol LogEntry has no `kernel` field). */
  function isKernel(entry: LogEntry): boolean {
    return entry.unit === "";
  }

  /** Protocol timestamps are Unix epoch seconds; render as HH:MM:SS. */
  function formatTimestamp(ts: number): string {
    const d = new Date(ts * 1000);
    return d.toLocaleTimeString([], { hour12: false });
  }

  function flush() {
    const batch = bufferRef.current;
    if (batch.length === 0) return;
    bufferRef.current = [];
    setLines((prev) => capLines([...prev, ...batch]));
  }

  function scheduleFlush() {
    if (frameRef.current !== null) return;
    frameRef.current = requestAnimationFrame(() => {
      frameRef.current = null;
      flush();
    });
  }

  function resumePaused() {
    if (pausedRef.current.length === 0) return;
    const pending = pausedRef.current;
    pausedRef.current = [];
    setPausedCount(0);
    bufferRef.current.push(...pending);
    scheduleFlush();
    setFollowing(true);
  }

  // Initial backlog with explicit loading/error/retry; released on unmount.
  useEffect(() => {
    let cancelled = false;
    setBacklogState("loading");
    setBacklogError(null);
    api
      .get<LogEntry[]>("/api/v1/modules/logs/entries")
      .then((entries) => {
        if (cancelled) return;
        setLines(capLines(entries));
        setBacklogState("ready");
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        setBacklogError(err);
        setBacklogState("error");
        // Backlog may fail while the live stream still works; keep streaming.
      });
    return () => {
      cancelled = true;
    };
  }, [api, reloadKey]);

  // Live stream, released when the window closes (docs/web.md constraint).
  useEffect(() => {
    const unsubscribe = subscribeSSE(
      "/api/v1/modules/logs/stream",
      {
        onOpen: () => setConnected(true),
        onError: () => setConnected(false),
        onEvent: (_name, data) => {
          let entry: LogEntry;
          try {
            entry = JSON.parse(data) as LogEntry;
          } catch {
            return;
          }
          if (followingRef.current) {
            bufferRef.current.push(entry);
            scheduleFlush();
          } else {
            pausedRef.current.push(entry);
            setPausedCount(pausedRef.current.length);
          }
        },
      },
      { baseUrl: api.baseUrl },
    );

    return () => {
      unsubscribe();
      if (frameRef.current !== null) cancelAnimationFrame(frameRef.current);
    };
  }, [api]);

  const filtered = useMemo(
    () =>
      lines.filter((entry) => {
        if (kernelOnly && !isKernel(entry)) return false;
        if (unitFilter && !entry.unit.includes(unitFilter)) return false;
        if (maxSeverity !== null && entry.priority > maxSeverity) return false;
        return true;
      }),
    [lines, unitFilter, kernelOnly, maxSeverity],
  );

  const virtualizer = useVirtualizer({
    count: filtered.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 26,
    overscan: 30,
  });

  // Keep pinned to the bottom while following.
  useLayoutEffect(() => {
    if (following && scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [lines, following]);

  function handleScroll() {
    const el = scrollRef.current;
    if (!el) return;
    const atBottom = el.scrollTop + el.clientHeight >= el.scrollHeight - 32;
    setFollowing(atBottom);
    if (atBottom) resumePaused();
  }

  return (
    <Card className="flex h-full flex-col">
      <CardHeader className="flex-wrap gap-2">
        <div className="flex items-center gap-2">
          <h2 className="text-sm font-semibold">{t(`logs.views.${view}`)}</h2>
          <Badge tone={connected ? "success" : "muted"}>
            {connected ? t("logs.connected") : t("logs.disconnected")}
          </Badge>
        </div>
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <input
            aria-label={t("logs.filter.unit")}
            value={unitFilter}
            onChange={(e) => setUnitFilter(e.target.value)}
            placeholder={t("logs.filter.unit")}
            className="h-7 w-44 rounded-nui-sm border border-nui-border bg-transparent px-2 text-xs outline-none focus:border-[var(--nastra-color-border-strong)]"
          />
        </div>
      </CardHeader>
      <CardBody className="relative flex-1 overflow-hidden p-0">
        {backlogState === "loading" && lines.length === 0 && (
          <div className="p-3">
            <LoadingState compact />
          </div>
        )}
        {backlogState === "error" && (
          <div className="border-b border-nui-border p-3">
            <ErrorState
              compact
              title={apiErrorTitle(backlogError, t)}
              detail={apiErrorDetail(backlogError)}
              onRetry={() => setReloadKey((value) => value + 1)}
            />
          </div>
        )}
        {backlogState === "ready" && filtered.length === 0 && (
          <div className="p-3">
            <EmptyState />
          </div>
        )}
        <div
          ref={scrollRef}
          onScroll={handleScroll}
          className="h-full overflow-auto font-mono text-xs"
        >
          <div
            style={{ height: virtualizer.getTotalSize(), position: "relative" }}
          >
            {virtualizer.getVirtualItems().map((item) => {
              const entry = filtered[item.index];
              if (!entry) return null;
              return (
                <div
                  key={item.key}
                  data-index={item.index}
                  ref={virtualizer.measureElement}
                  className="absolute left-0 top-0 flex w-full gap-2 px-3 py-0.5 hover:bg-zinc-50 dark:hover:bg-zinc-800/50"
                  style={{ transform: `translateY(${item.start}px)` }}
                >
                  <span className="shrink-0 text-zinc-400">{formatTimestamp(entry.timestamp)}</span>
                  <span className="shrink-0 w-16 text-zinc-500">
                    {isKernel(entry) ? "kernel" : entry.unit || "—"}
                  </span>
                  <span className="shrink-0 w-14 text-zinc-500">
                    {PRIORITY_LABELS[entry.priority] ?? String(entry.priority)}
                  </span>
                  <span className="whitespace-pre-wrap">{entry.message}</span>
                </div>
              );
            })}
          </div>
        </div>
        {!following && pausedCount > 0 && (
          <div className="absolute bottom-3 left-1/2 -translate-x-1/2">
            <Button size="sm" variant="secondary" onClick={resumePaused}>
              {t("logs.resume", { count: pausedCount })}
            </Button>
          </div>
        )}
      </CardBody>
    </Card>
  );
}