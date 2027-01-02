import { ApiError, type ApiErrorBody, type ErrorCode } from "./types";

export interface ApiClientOptions {
  /** Empty string means same-origin, e.g. the embedded nastra-web server. */
  baseUrl?: string;
  /**
   * CSRF token for write requests. Read it from a non-HttpOnly cookie or a
   * bootstrap response; never store credentials in localStorage (docs/web.md).
   */
  csrfToken?: string | (() => string | null | undefined);
}

export interface RequestOptions {
  method?: "GET" | "POST" | "PATCH" | "PUT" | "DELETE";
  body?: unknown;
  signal?: AbortSignal;
  query?: Record<string, string | number | boolean | undefined>;
}

const SAFE_METHODS = new Set(["GET", "HEAD", "OPTIONS"]);
/** Cookie carrying the CSRF token; readable by the SPA, unlike the session cookie. */
const CSRF_COOKIE = "nastra_csrf";
/** Header nastra-web verifies on every write (docs/api.md). */
const CSRF_HEADER = "x-nastra-csrf";

/** Window event fired when a request is rejected with FORBIDDEN; the
 * permission hooks listen and refetch effective permissions (docs/access.md:
 * 收到权限相关事件或 403 时失效重取). */
export const PERMISSIONS_CHANGED_EVENT = "nastra-permissions-changed";

/** Status fallback when a proxy or static host returns an error without a JSON code. */
function fallbackCode(status: number): ErrorCode {
  switch (status) {
    case 401:
      return "UNAUTHORIZED";
    case 403:
      return "FORBIDDEN";
    case 413:
      return "UPLOAD_TOO_LARGE";
    case 429:
      return "RATE_LIMITED";
    case 501:
      return "NOT_IMPLEMENTED";
    default:
      return "INTERNAL";
  }
}

function readCsrfCookie(): string | undefined {
  if (typeof document === "undefined") return undefined;
  for (const part of document.cookie.split(";")) {
    const trimmed = part.trim();
    if (trimmed.startsWith(`${CSRF_COOKIE}=`)) {
      return decodeURIComponent(trimmed.slice(CSRF_COOKIE.length + 1));
    }
  }
  return undefined;
}

export class ApiClient {
  /** Base URL prefix, also used for SSE stream endpoints. */
  readonly baseUrl: string;
  private readonly csrfToken?: ApiClientOptions["csrfToken"];

  constructor(options: ApiClientOptions = {}) {
    this.baseUrl = options.baseUrl ?? "";
    this.csrfToken = options.csrfToken;
  }

  private urlFor(path: string, query?: RequestOptions["query"]): string {
    const url = `${this.baseUrl}${path}`;
    if (!query) return url;
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(query)) {
      if (value !== undefined) params.set(key, String(value));
    }
    const qs = params.toString();
    return qs ? `${url}?${qs}` : url;
  }

  /** CSRF token for write requests: explicit option first, then the cookie. */
  private csrf(): string | undefined {
    const token =
      typeof this.csrfToken === "function" ? this.csrfToken() : this.csrfToken;
    return token ?? readCsrfCookie();
  }

  private async parse<T>(response: Response): Promise<T> {
    const text = await response.text();
    let data: unknown;
    try {
      data = text ? (JSON.parse(text) as unknown) : undefined;
    } catch {
      data = undefined;
    }
    if (!response.ok) {
      const body = (data ?? {}) as Partial<ApiErrorBody>;
      // A 403 means the caller's effective permissions changed (or the first
      // fetch raced a role change): signal the permission hooks to refetch.
      if (body.code === "FORBIDDEN" && typeof window !== "undefined") {
        window.dispatchEvent(new Event(PERMISSIONS_CHANGED_EVENT));
      }
      throw new ApiError(
        body.code ?? fallbackCode(response.status),
        body.message ?? response.statusText,
        response.status,
        body.request_id ?? "",
      );
    }
    return data as T;
  }

  async request<T>(path: string, options: RequestOptions = {}): Promise<T> {
    const method = options.method ?? "GET";
    const headers: Record<string, string> = { Accept: "application/json" };

    if (options.body !== undefined) {
      headers["Content-Type"] = "application/json";
    }
    if (!SAFE_METHODS.has(method)) {
      const token = this.csrf();
      if (token) headers[CSRF_HEADER] = token;
    }

    // Session auth is an HttpOnly + SameSite cookie, so requests must carry it.
    const response = await fetch(this.urlFor(path, options.query), {
      method,
      headers,
      body: options.body === undefined ? undefined : JSON.stringify(options.body),
      credentials: "include",
      signal: options.signal,
    });

    return this.parse<T>(response);
  }

  /**
   * Upload a `multipart/form-data` body (e.g. a wallpaper file). The browser
   * sets the boundary header itself, so no Content-Type is passed here.
   */
  async upload<T>(path: string, form: FormData, signal?: AbortSignal): Promise<T> {
    const headers: Record<string, string> = { Accept: "application/json" };
    const token = this.csrf();
    if (token) headers[CSRF_HEADER] = token;
    const response = await fetch(this.urlFor(path), {
      method: "POST",
      headers,
      body: form,
      credentials: "include",
      signal,
    });
    return this.parse<T>(response);
  }

  get<T>(path: string, query?: RequestOptions["query"], signal?: AbortSignal): Promise<T> {
    return this.request<T>(path, { method: "GET", query, signal });
  }

  post<T>(path: string, body?: unknown): Promise<T> {
    return this.request<T>(path, { method: "POST", body });
  }

  patch<T>(path: string, body?: unknown): Promise<T> {
    return this.request<T>(path, { method: "PATCH", body });
  }

  put<T>(path: string, body?: unknown): Promise<T> {
    return this.request<T>(path, { method: "PUT", body });
  }

  delete<T>(path: string, body?: unknown): Promise<T> {
    return this.request<T>(path, { method: "DELETE", body });
  }
}
