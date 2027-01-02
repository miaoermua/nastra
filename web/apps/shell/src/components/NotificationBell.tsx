import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { useNavigate } from "react-router-dom";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Bell, X } from "lucide-react";
import {
  apiErrorDetail,
  apiErrorText,
  apiErrorTitle,
  subscribeSSE,
  useApiClient,
  type NotificationItem,
  type NotificationList,
} from "@nastra/api";
import { Button, EmptyState, ErrorState, LoadingState, toast } from "@nastra/ui";

const NOTIFICATION_LIMIT = 30;

function formatTime(epochSeconds: number): string {
  if (!epochSeconds) return "—";
  return new Date(epochSeconds * 1000).toLocaleString();
}

function isNotificationItem(value: unknown): value is NotificationItem {
  if (typeof value !== "object" || value === null) return false;
  const item = value as Partial<NotificationItem>;
  return (
    typeof item.id === "string" &&
    typeof item.title === "string" &&
    typeof item.body === "string" &&
    typeof item.created_at === "number" &&
    typeof item.read === "boolean"
  );
}

/**
 * Top-right bell with unread badge and a drawer (docs/design.md "通知").
 * Pushes arrive over SSE as `notification.new`; the query cache is updated in
 * place and a system notification is shown when the browser allows it.
 */
export function NotificationBell() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const api = useApiClient();
  const queryClient = useQueryClient();
  const [open, setOpen] = useState(false);

  const query = useQuery({
    queryKey: ["notifications"],
    queryFn: ({ signal }) =>
      api.get<NotificationList>(
        "/api/v1/notifications",
        { limit: NOTIFICATION_LIMIT },
        signal,
      ),
  });

  const markRead = useMutation({
    mutationFn: (id: string) =>
      api.patch<NotificationItem>(`/api/v1/notifications/${id}/read`),
    onError: (error) => toast.error(apiErrorText(error, t)),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["notifications"] }),
  });

  const markAllRead = useMutation({
    mutationFn: () => api.post<{ unread_count: number }>("/api/v1/notifications/read-all"),
    onError: (error) => toast.error(apiErrorText(error, t)),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["notifications"] }),
  });

  const clearAll = useMutation({
    mutationFn: () => api.delete<void>("/api/v1/notifications"),
    onError: (error) => toast.error(apiErrorText(error, t)),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["notifications"] }),
  });

  // Ask for the browser notification permission once on first load.
  useEffect(() => {
    if (typeof Notification !== "undefined" && Notification.permission === "default") {
      void Notification.requestPermission();
    }
  }, []);

  // SSE push: prepend to the cache and surface a system notification.
  useEffect(() => {
    const unsubscribe = subscribeSSE(
      "/api/v1/notifications/stream",
      {
        onEvent: (event, data) => {
          if (event !== "notification.new") return;
          let parsed: unknown;
          try {
            parsed = JSON.parse(data);
          } catch {
            return;
          }
          if (!isNotificationItem(parsed)) return;
          const incoming = parsed;
          queryClient.setQueryData<NotificationList>(["notifications"], (previous) => {
            if (!previous) return previous;
            return {
              ...previous,
              items: [incoming, ...previous.items.filter((item) => item.id !== incoming.id)].slice(
                0,
                NOTIFICATION_LIMIT,
              ),
              unread_count: previous.unread_count + (incoming.read ? 0 : 1),
            };
          });
          if (typeof Notification !== "undefined" && Notification.permission === "granted") {
            new Notification(incoming.title, { body: incoming.body });
          }
        },
        onOpen: () => void queryClient.invalidateQueries({ queryKey: ["notifications"] }),
      },
      { baseUrl: api.baseUrl, events: ["notification.new"] },
    );
    return unsubscribe;
  }, [api, queryClient]);

  // Esc closes the drawer.
  useEffect(() => {
    if (!open) return;
    function onKey(event: KeyboardEvent): void {
      if (event.key === "Escape") setOpen(false);
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open]);

  const items = query.data?.items ?? [];
  const unread = query.data?.unread_count ?? items.filter((item) => !item.read).length;
  const error = query.error ?? markRead.error ?? markAllRead.error ?? clearAll.error;

  /** Open a notification's in-app link (e.g. a disk's SMART subpage) and
   * mark the item read. Without a link only the read state changes. */
  function openItem(item: NotificationItem) {
    if (!item.read) markRead.mutate(item.id);
    if (!item.link) return;
    setOpen(false);
    navigate(item.link);
  }

  return (
    <div className="relative">
      <button
        type="button"
        aria-label={
          unread > 0
            ? t("notifications.bellUnread", { count: unread })
            : t("notifications.title")
        }
        aria-expanded={open}
        onClick={() => setOpen((value) => !value)}
        className="nui-interactive relative flex h-8 w-8 items-center justify-center rounded-full text-nui-text-muted hover:bg-[var(--nastra-color-surface-hover)] hover:text-nui-text"
      >
        <Bell size={16} strokeWidth={2} />
        {unread > 0 && (
          <span className="absolute -right-0.5 -top-0.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-red-600 px-1 text-[10px] font-medium leading-none text-white">
            {unread > 99 ? "99+" : unread}
          </span>
        )}
      </button>

      {open &&
        createPortal(
          <>
            <div className="fixed inset-0 z-40" onClick={() => setOpen(false)} />
            <div
              role="dialog"
              aria-label={t("notifications.title")}
              className="nui-anim-drawer nui-glass fixed bottom-0 right-0 top-0 z-50 flex w-80 max-w-full flex-col overflow-hidden border-l border-nui-glass-border shadow-nui-floating"
            >
            <div className="flex items-center gap-2 border-b border-nui-border px-3 py-2">
              <h2 className="flex-1 text-xs font-semibold">{t("notifications.title")}</h2>
              <Button
                size="sm"
                variant="ghost"
                disabled={unread === 0 || markAllRead.isPending}
                onClick={() => markAllRead.mutate()}
              >
                {t("notifications.markAllRead")}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={items.length === 0 || clearAll.isPending}
                onClick={() => clearAll.mutate()}
              >
                {t("notifications.clear")}
              </Button>
              <button
                type="button"
                aria-label={t("notifications.close")}
                onClick={() => setOpen(false)}
                className="text-zinc-400 hover:text-zinc-700 dark:hover:text-zinc-200"
              >
                <X size={14} strokeWidth={2} />
              </button>
            </div>

            <div className="flex-1 overflow-auto overscroll-contain">
              {query.isPending && (
                <div className="p-3">
                  <LoadingState compact label={t("notifications.loading")} />
                </div>
              )}
              {error && (
                <div className="p-3">
                  <ErrorState
                    compact
                    title={apiErrorTitle(error, t)}
                    detail={apiErrorDetail(error)}
                    onRetry={() => void query.refetch()}
                  />
                </div>
              )}
              {query.data && items.length === 0 && !error && (
                <div className="p-3">
                  <EmptyState label={t("notifications.empty")} />
                </div>
              )}
              {items.length > 0 && (
                <ul>
                  {items.map((item) => (
                    <li
                      key={item.id}
                      className={
                        "border-b border-zinc-100 px-3 py-2 text-xs dark:border-zinc-800 " +
                        (item.read ? "" : "bg-zinc-50 dark:bg-zinc-800/50")
                      }
                    >
                      <div className="flex items-start gap-2">
                        {!item.read && (
                          <span
                            aria-label={t("notifications.unread")}
                            className="mt-1 h-1.5 w-1.5 shrink-0 rounded-full bg-sky-500"
                          />
                        )}
                        <div className="min-w-0 flex-1">
                          {item.link ? (
                            <button
                              type="button"
                              onClick={() => openItem(item)}
                              className="block w-full text-left font-medium hover:underline"
                            >
                              {item.title}
                            </button>
                          ) : (
                            <p className="font-medium">{item.title}</p>
                          )}
                          <p className="mt-0.5 whitespace-pre-wrap text-zinc-600 dark:text-zinc-400">
                            {item.body}
                          </p>
                          <div className="mt-1 flex items-center gap-2 text-[10px] text-zinc-400">
                            <time dateTime={new Date(item.created_at * 1000).toISOString()}>
                              {formatTime(item.created_at)}
                            </time>
                            {item.link && (
                              <button
                                type="button"
                                className="text-sky-600 hover:underline dark:text-sky-400"
                                onClick={() => openItem(item)}
                              >
                                {t("notifications.open")}
                              </button>
                            )}
                            {!item.read && (
                              <button
                                type="button"
                                className="text-sky-600 hover:underline dark:text-sky-400"
                                disabled={markRead.isPending}
                                onClick={() => markRead.mutate(item.id)}
                              >
                                {t("notifications.markRead")}
                              </button>
                            )}
                          </div>
                        </div>
                      </div>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </div>
        </>,
          document.body,
        )}
    </div>
  );
}
