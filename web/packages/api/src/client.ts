import { ApiError, type ApiErrorBody } from "./types";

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

  async request<T>(path: string, options: RequestOptions = {}): Promise<T> {
    const method = options.method ?? "GET";
    const headers: Record<string, string> = { Accept: "application/json" };

    if (options.body !== undefined) {
      headers["Content-Type"] = "application/json";
    }
    if (!SAFE_METHODS.has(method)) {
      const token =
        typeof this.csrfToken === "function" ? this.csrfToken() : this.csrfToken;
      if (token) headers["X-CSRF-Token"] = token;
    }

    // Session auth is an HttpOnly + SameSite cookie, so requests must carry it.
    const response = await fetch(this.urlFor(path, options.query), {
      method,
      headers,
      body: options.body === undefined ? undefined : JSON.stringify(options.body),
      credentials: "include",
      signal: options.signal,
    });

    const text = await response.text();
    const data = text ? (JSON.parse(text) as unknown) : undefined;

    if (!response.ok) {
      const body = (data ?? {}) as Partial<ApiErrorBody>;
      throw new ApiError(
        body.code ?? "INTERNAL",
        body.message ?? response.statusText,
        response.status,
        body.request_id ?? "",
      );
    }
    return data as T;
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

  delete<T>(path: string, body?: unknown): Promise<T> {
    return this.request<T>(path, { method: "DELETE", body });
  }
}