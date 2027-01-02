import { ApiError } from "./types";

export type Translate = (key: string, options?: Record<string, unknown>) => string;

export type ErrorCategory =
  | "auth"
  | "forbidden"
  | "rate"
  | "plan"
  | "disabled"
  | "validation"
  | "not_found"
  | "conflict"
  | "unsupported"
  | "network"
  | "server"
  | "unknown";

const CATEGORIES: Record<string, ErrorCategory> = {
  UNAUTHORIZED: "auth",
  TWO_FACTOR_REQUIRED: "auth",
  FORBIDDEN: "forbidden",
  RATE_LIMITED: "rate",
  PLAN_REQUIRED: "plan",
  PLAN_STALE: "plan",
  MODULE_DISABLED: "disabled",
  MODULE_UNAVAILABLE: "disabled",
  INVALID_REQUEST: "validation",
  PATH_NOT_ALLOWED: "validation",
  UPLOAD_TOO_LARGE: "validation",
  FILE_NOT_FOUND: "not_found",
  SERVICE_NOT_FOUND: "not_found",
  NOT_FOUND: "not_found",
  TARGET_EXISTS: "conflict",
  ROLE_NAME_TAKEN: "conflict",
  ROLE_IN_USE: "conflict",
  ROLE_IMMUTABLE: "conflict",
  UNKNOWN_PERMISSION: "validation",
  UNSUPPORTED: "unsupported",
  NOT_IMPLEMENTED: "unsupported",
  INTERNAL: "server",
};

/** Semantic category for callers that need to branch on a failure (docs/api.md). */
export function errorCategory(error: unknown): ErrorCategory {
  if (error instanceof ApiError) {
    return CATEGORIES[error.code] ?? "unknown";
  }
  if (error instanceof DOMException && error.name === "AbortError") return "unknown";
  if (error instanceof TypeError) return "network";
  return "unknown";
}

/** True when the server rejected an expired or missing session. */
export function isAuthError(error: unknown): boolean {
  return errorCategory(error) === "auth";
}

/** Localized headline for a stable error code; unknown codes keep their raw value. */
export function errorCodeTitle(code: string, t: Translate): string {
  const key = `error.codes.${code}`;
  const text = t(key);
  return text !== key ? text : `${t("error.unknown")} (${code})`;
}

function statusTitle(status: number, t: Translate): string | null {
  switch (status) {
    case 404:
      return t("error.codes.HTTP_404");
    case 408:
      return t("error.codes.HTTP_408");
    case 502:
      return t("error.codes.HTTP_502");
    case 503:
      return t("error.codes.HTTP_503");
    case 504:
      return t("error.codes.HTTP_504");
    default:
      return null;
  }
}

/** Localized headline for a stored `{ code, status }` pair (e.g. resource polling). */
export function errorInfoTitle(code: string, status: number | undefined, t: Translate): string {
  if (code === "INTERNAL" && status !== undefined) {
    const specific = statusTitle(status, t);
    if (specific) return specific;
  }
  return errorCodeTitle(code, t);
}

/** Localized headline for an error, keyed strictly by `code`, never by `message`. */
export function apiErrorTitle(error: unknown, t: Translate): string {
  if (error instanceof DOMException && error.name === "AbortError") {
    return t("error.aborted");
  }
  if (error instanceof ApiError) {
    return errorInfoTitle(error.code, error.status, t);
  }
  if (error instanceof TypeError) return t("error.codes.NETWORK");
  return error instanceof Error && error.message
    ? `${t("error.unknown")}: ${error.message}`
    : t("error.unknown");
}

/** Raw server detail plus request id, for expandable error panels. */
export function apiErrorDetail(error: unknown): string {
  if (!(error instanceof ApiError)) {
    return error instanceof Error ? error.message : "";
  }
  const parts = [error.message, error.requestId ? `request_id: ${error.requestId}` : ""];
  return parts.filter(Boolean).join(" · ");
}

/** One-line message for toasts and inline alerts. */
export function apiErrorText(error: unknown, t: Translate): string {
  const title = apiErrorTitle(error, t);
  if (error instanceof DOMException && error.name === "AbortError") return title;
  const detail = apiErrorDetail(error);
  return detail ? `${title} — ${detail}` : title;
}
