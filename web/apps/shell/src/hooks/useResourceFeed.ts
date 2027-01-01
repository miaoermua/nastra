import { useEffect } from "react";
import { ApiError, useApiClient, type SystemResources } from "@nastra/api";
import { useResourcesStore } from "../store";

/** Poll interval for GET /api/v1/system/resources (docs/design.md). */
export const RESOURCE_POLL_INTERVAL_MS = 2000;

/**
 * One shared resource feed for the resource monitor window and the desktop
 * widgets ("同一个来源"): polling is reference-counted and lives in the shell
 * store, so any number of consumers share a single request loop and snapshot.
 */
let subscribers = 0;
let timer: number | undefined;
let controller: AbortController | null = null;

function stopFeed(): void {
  if (timer !== undefined) {
    window.clearTimeout(timer);
    timer = undefined;
  }
  controller?.abort();
  controller = null;
}

async function pollLoop(api: ReturnType<typeof useApiClient>): Promise<void> {
  if (subscribers === 0) return;
  try {
    const snapshot = await api.get<SystemResources>(
      "/api/v1/system/resources",
      undefined,
      controller?.signal,
    );
    if (subscribers > 0) useResourcesStore.getState().push(snapshot);
  } catch (error) {
    if (subscribers === 0) return;
    if (error instanceof DOMException && error.name === "AbortError") return;
    if (error instanceof ApiError) {
      useResourcesStore
        .getState()
        .setError({ code: error.code, message: error.message, status: error.status });
    } else if (error instanceof Error) {
      useResourcesStore.getState().setError({ code: "NETWORK", message: error.message });
    } else {
      useResourcesStore.getState().setError({ code: "INTERNAL", message: String(error) });
    }
  } finally {
    if (subscribers > 0) {
      timer = window.setTimeout(() => void pollLoop(api), RESOURCE_POLL_INTERVAL_MS);
    }
  }
}

export function useResourceFeed(enabled = true): void {
  const api = useApiClient();
  useEffect(() => {
    if (!enabled) return;
    subscribers += 1;
    if (subscribers === 1) {
      controller = new AbortController();
      void pollLoop(api);
    }
    return () => {
      subscribers = Math.max(0, subscribers - 1);
      if (subscribers === 0) {
        stopFeed();
        useResourcesStore.getState().reset();
      }
    };
  }, [enabled, api]);
}
