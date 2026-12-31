/**
 * SSE subscription helper for docs/api.md streams (logs, events, job progress).
 * Returns an unsubscribe function; call it on unmount or when a window closes
 * so no background subscriptions leak (docs/web.md constraint).
 */

export interface SseHandlers {
  onEvent: (event: string, data: string) => void;
  onOpen?: () => void;
  onError?: (error: Event) => void;
}

export interface SseOptions {
  /** Prepended to `path` when building the URL. Empty means same-origin. */
  baseUrl?: string;
}

export function sseUrl(baseUrl: string | undefined, path: string): string {
  return `${baseUrl ?? ""}${path}`;
}

export function subscribeSSE(
  url: string,
  handlers: SseHandlers,
  options: SseOptions = {},
): () => void {
  const source = new EventSource(sseUrl(options.baseUrl, url), {
    withCredentials: true,
  });
  source.onopen = () => handlers.onOpen?.();
  source.onerror = (event) => handlers.onError?.(event);
  source.onmessage = (event) => handlers.onEvent("message", event.data);
  // Named events (e.g. "log", "job") forward through onmessage in some
  // browsers; register a generic listener per known event name instead.
  for (const name of ["log", "event", "job", "module"]) {
    source.addEventListener(name, (event: MessageEvent<string>) => {
      handlers.onEvent(name, event.data);
    });
  }
  return () => source.close();
}