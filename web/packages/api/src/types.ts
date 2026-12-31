// Hand-written mirror of docs/api.md until OpenAPI generation lands.
// The server exports OpenAPI from utoipa; once that exists, regenerate these
// types and delete this file. Clients must ignore unknown fields (docs/api.md,
// compatibility rules), so adding fields here is safe but renaming is not.

/** Known error codes. Unknown codes from newer servers stay valid strings. */
export const ERROR_CODES = [
  "SERVICE_NOT_FOUND",
  "MODULE_DISABLED",
  "PLAN_REQUIRED",
  "PLAN_STALE",
  "UNAUTHORIZED",
  "FORBIDDEN",
  "CSRF_FAILED",
  "RATE_LIMITED",
  "BAD_REQUEST",
  "INTERNAL",
] as const;

export type ErrorCode = (typeof ERROR_CODES)[number] | (string & {});

/** Error body per docs/api.md: clients switch on `code`, never parse `message`. */
export interface ApiErrorBody {
  code: ErrorCode;
  message: string;
  request_id?: string;
}

export class ApiError extends Error {
  readonly code: ErrorCode;
  readonly status: number;
  readonly requestId?: string;

  constructor(code: ErrorCode, message: string, status: number, requestId?: string) {
    super(message);
    this.name = "ApiError";
    this.code = code;
    this.status = status;
    this.requestId = requestId;
  }
}

/** `enabled` | `disabled` (user toggled off) | `unavailable` (conditions not met). */
export type ModuleState = "enabled" | "disabled" | "unavailable";

export interface LocalizedName {
  zh: string;
  en: string;
}

/** GET /api/v1/system */
export interface SystemInfo {
  hostname: string;
  distribution: string;
  kernel: string;
  uptime_seconds: number;
}

/** GET /api/v1/modules */
export interface ModuleSummary {
  id: string;
  version: string;
  api_version: number;
  name: LocalizedName;
  state: ModuleState;
  permissions?: string[];
  providers?: string[];
}

/** Actions on GET /api/v1/modules/services/units. */
export type UnitAction = "start" | "stop" | "restart" | "enable" | "disable";

/** GET /api/v1/modules/services/units */
export interface ServiceUnit {
  name: string;
  description?: string;
  /** systemd LoadState, e.g. "loaded" | "not-found" | "masked". */
  load_state: string;
  /** systemd ActiveState, e.g. "active" | "inactive" | "failed". */
  active_state: string;
  sub_state?: string;
  enabled?: boolean;
}

/** GET /api/v1/modules/logs/entries and the SSE stream payload. */
export interface LogEntry {
  /** ISO 8601 timestamp from journald. */
  timestamp: string;
  message: string;
  unit?: string;
  /** syslog priority value 0-7. */
  priority?: number;
  /** True for kernel messages (no unit). */
  kernel?: boolean;
}

export type JobStatus = "queued" | "running" | "succeeded" | "failed" | "canceled";

/** GET /api/v1/jobs/{id} — long-running task status, persisted server-side. */
export interface Job {
  id: string;
  status: JobStatus;
  /** Optional human label of what the job does. */
  description?: string;
  created_at?: string;
  finished_at?: string;
  /** Error summary when status is "failed". */
  error?: string;
}

/** Two-step flow for dangerous operations (docs/api.md). */
export interface Plan {
  plan_id: string;
  /** ISO 8601 expiry; plans live for 10 minutes. */
  expires_at: string;
  steps: Array<{ description: string }>;
  affected: string[];
}