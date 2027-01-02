/**
 * Current-user permission hooks (docs/access.md, 「管理界面」):
 *
 * ```ts
 * usePermission("system.services.manage");            // boolean
 * usePermissions(["files.write", "logs.read"], "any"); // any | all
 * ```
 *
 * Components never hardcode role names — they ask for permissions only. The
 * effective permissions come from `GET /api/v1/users/me/effective-permissions`,
 * fetched once per sign-in; the cache is invalidated and refetched when a
 * permission-related event arrives or any request is rejected with 403
 * (`ApiClient` dispatches `PERMISSIONS_CHANGED_EVENT` on FORBIDDEN).
 */

import { useEffect, useSyncExternalStore } from "react";
import { PERMISSIONS_CHANGED_EVENT, type ApiClient } from "./client";
import { useApiClient } from "./provider";
import type { EffectivePermissions } from "./types";

export type PermissionMode = "any" | "all";

export interface MyPermissionsState {
  data: EffectivePermissions | null;
  status: "idle" | "loading" | "ready" | "error";
  error: unknown;
}

/** Shared cache: one fetch per sign-in, every hook reads the same snapshot. */
let state: MyPermissionsState = { data: null, status: "idle", error: null };
let client: ApiClient | null = null;
let inflight: Promise<void> | null = null;
const listeners = new Set<() => void>();

function setState(next: MyPermissionsState): void {
  state = next;
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot(): MyPermissionsState {
  return state;
}

/** Fetch `me/effective-permissions` once; concurrent callers share the flight. */
function fetchOnce(): void {
  if (!client || inflight || state.status === "ready") return;
  const active = client;
  inflight = active
    .get<EffectivePermissions>("/api/v1/users/me/effective-permissions")
    .then((data) => setState({ data, status: "ready", error: null }))
    .catch((error) => setState({ data: null, status: "error", error }))
    .finally(() => {
      inflight = null;
    });
  setState({ ...state, status: "loading" });
}

/** Drop the cache and refetch; call after role changes that could affect the
 * current user, or when the app learns permissions changed out-of-band. */
export function invalidateMyPermissions(): void {
  setState({ data: null, status: "idle", error: null });
  fetchOnce();
}

/** The caller's effective permissions; starts the fetch on first mount. */
export function useMyPermissions(): MyPermissionsState {
  const api = useApiClient();
  useEffect(() => {
    client = api;
    const onPermissionsChanged = () => {
      setState({ data: null, status: "idle", error: null });
      fetchOnce();
    };
    window.addEventListener(PERMISSIONS_CHANGED_EVENT, onPermissionsChanged);
    if (state.status === "idle") fetchOnce();
    return () => {
      window.removeEventListener(PERMISSIONS_CHANGED_EVENT, onPermissionsChanged);
    };
  }, [api]);
  return useSyncExternalStore(subscribe, getSnapshot);
}

/** Whether the current user holds one permission (super_admin covers all). */
export function usePermission(permission: string): boolean {
  const { data } = useMyPermissions();
  if (!data) return false;
  return data.wildcard || data.permissions.includes(permission);
}

/** Whether the current user holds the listed permissions (`any`/`all`). */
export function usePermissions(permissions: string[], mode: PermissionMode = "any"): boolean {
  const { data } = useMyPermissions();
  if (!data) return false;
  const holds = (permission: string) =>
    data.wildcard || data.permissions.includes(permission);
  return mode === "all" ? permissions.every(holds) : permissions.some(holds);
}