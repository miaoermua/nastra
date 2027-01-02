// Hand-written mirror of docs/api.md and crates/protocol/src/lib.rs until
// OpenAPI generation lands. The server exports OpenAPI from utoipa; once that
// exists, regenerate these types and delete this file. Clients must ignore
// unknown fields (docs/api.md, compatibility rules), so adding fields here is
// safe but renaming is not.

/** Complete set of stable error codes from the protocol crate and docs/api.md.
 * Unknown codes from newer servers stay valid strings. */
export const ERROR_CODES = [
  "MODULE_DISABLED",
  "MODULE_UNAVAILABLE",
  "PLAN_REQUIRED",
  "PLAN_STALE",
  "SERVICE_NOT_FOUND",
  "UNAUTHORIZED",
  "FORBIDDEN",
  "INVALID_REQUEST",
  "INTERNAL",
  "UNSUPPORTED",
  "RATE_LIMITED",
  "TWO_FACTOR_REQUIRED",
  "NOT_IMPLEMENTED",
  "PATH_NOT_ALLOWED",
  "FILE_NOT_FOUND",
  "UPLOAD_TOO_LARGE",
  "TARGET_EXISTS",
  "NOT_FOUND",
  "ROLE_IMMUTABLE",
  "ROLE_NAME_TAKEN",
  "ROLE_IN_USE",
  "UNKNOWN_PERMISSION",
] as const;

export type ErrorCode = (typeof ERROR_CODES)[number] | (string & {});

/** Error body per docs/api.md: clients switch on `code`, never parse `message`. */
export interface ApiErrorBody {
  code: ErrorCode;
  message: string;
  request_id: string;
}

export class ApiError extends Error {
  readonly code: ErrorCode;
  readonly status: number;
  readonly requestId: string;

  constructor(code: ErrorCode, message: string, status: number, requestId: string) {
    super(message);
    this.name = "ApiError";
    this.code = code;
    this.status = status;
    this.requestId = requestId;
  }
}

/** Module state per protocol `ModuleState` (snake_case on the wire). */
export type ModuleState = "unavailable" | "disabled" | "active" | "external" | "degraded";

export interface LocalizedName {
  zh: string;
  en: string;
}

/** GET /api/v1/system — mirrors protocol `SystemInfo`. */
export interface SystemInfo {
  hostname: string;
  distro: string;
  kernel: string;
  uptime_seconds: number;
  /** nastra-web version, when the server reports it (additive field). */
  nastra_version?: string;
}

/** GET /api/v1/modules — mirrors protocol `ModuleSummary`. */
export interface ModuleSummary {
  id: string;
  version: string;
  name: LocalizedName;
  state: ModuleState;
  provider: string;
  /** Why the module is unavailable/degraded, when reported. */
  reason?: string;
  permissions: string[];
  providers: string[];
}

/** Actions on unit endpoints, matching protocol `AgentRequest` variants. */
export type UnitAction = "start" | "stop" | "restart" | "enable" | "disable";

/** GET /api/v1/modules/services/units — mirrors protocol `ServiceUnit`. */
export interface ServiceUnit {
  name: string;
  description: string;
  /** systemd ActiveState, e.g. "active" | "inactive" | "failed". */
  active_state: string;
  /** systemd SubState, e.g. "running" | "exited". */
  sub_state: string;
  /** systemd LoadState, e.g. "loaded" | "not-found" | "masked". */
  load_state: string;
  enabled: boolean;
}

/** A journal entry — mirrors protocol `LogEntry`. Timestamp is a Unix epoch
 * number; `cursor` supports resume/catch-up on the log stream. */
export interface LogEntry {
  timestamp: number;
  unit: string;
  /** syslog priority value 0-7. */
  priority: number;
  message: string;
  cursor: string;
}

/** Query parameters for GET /api/v1/modules/logs/entries — protocol `LogQuery`. */
export interface LogQuery {
  unit?: string;
  kernel?: boolean;
  /** Show entries at or below this priority (smaller = more severe). */
  priority?: number;
  since?: number;
  cursor?: string;
}

/** Job lifecycle per docs/tasks.md state machine. NOTE: the protocol crate
 * currently serializes `pending` and has no `cancelled`; the docs are the
 * contract for the state machine — flagged for a protocol-side fix. */
export type JobStatus = "queued" | "running" | "succeeded" | "failed" | "cancelled";

/** GET /api/v1/jobs/{id} — mirrors protocol `Job`. */
export interface Job {
  id: string;
  status: JobStatus;
  action: string;
  target: string;
  error?: string;
  created_at: number;
  finished_at?: number;
}

/** 202 body for accepted long-running operations (docs/api.md, docs/tasks.md). */
export interface JobAccepted {
  job_id: string;
  status: JobStatus;
}

/** One step inside a dangerous-operation plan — protocol `PlanStep`. */
export interface PlanStep {
  description: string;
  operation: string;
}

/** Two-step plan — mirrors protocol `Plan`. The docs call the identifier
 * `plan_id`; the wire field is `id`. */
export interface Plan {
  id: string;
  action: string;
  target: string;
  steps: PlanStep[];
  impact: string;
  resource_fingerprint: string;
  created_at: number;
  expires_at: number;
}

/** CPU usage of one sampling tick, 0-100 per entry. */
export interface CpuUsage {
  total_percent: number;
  per_core: number[];
  /** Best-effort CPU package temperature in °C, when the host exposes one. */
  temperature_c?: number | null;
}

/** Kind of an active swap area reported by `/proc/swaps`. */
export type SwapKind = "file" | "partition" | "zram" | "other";

/** One active swap area, with optional zram compression details from sysfs. */
export interface SwapDevice {
  name: string;
  kind: SwapKind;
  size_bytes: number;
  used_bytes: number;
  priority: number;
  comp_algorithm?: string | null;
  orig_data_size?: number | null;
  compressed_data_size?: number | null;
  mem_used_total?: number | null;
}

/** Memory usage in bytes. `available_bytes` is what the kernel reports as
 * reclaimable, not `total - used`. `used_bytes` excludes reclaimable cache and
 * buffers so used + buffers + cached + free equals `total_bytes`. */
export interface MemoryUsage {
  total_bytes: number;
  used_bytes: number;
  available_bytes: number;
  free_bytes: number;
  buffers_bytes: number;
  cached_bytes: number;
  swap_total_bytes: number;
  swap_used_bytes: number;
  swap_devices?: SwapDevice[];
}

/** One network interface's throughput counters. */
export interface NetworkInterfaceUsage {
  name: string;
  rx_bytes_per_sec: number;
  tx_bytes_per_sec: number;
  rx_total_bytes: number;
  tx_total_bytes: number;
}

/** Aggregate network throughput (loopback and virtual bridges excluded). */
export interface NetworkUsage {
  rx_bytes_per_sec: number;
  tx_bytes_per_sec: number;
  rx_total_bytes: number;
  tx_total_bytes: number;
  interfaces: NetworkInterfaceUsage[];
}

/** Physical disk throughput, busy percentage and mount points. */
export interface DiskUsage {
  name: string;
  model: string;
  size_bytes: number;
  temperature_c?: number | null;
  busy_percent: number;
  read_bytes_per_sec: number;
  write_bytes_per_sec: number;
  mountpoints: string[];
}

/** One process row in the resource snapshot (ps/cgroup sample). */
export interface ResourceProcess {
  pid: number;
  ppid: number;
  name: string;
  user: string;
  cpu_percent: number;
  /** Resident set size in bytes. */
  memory_bytes: number;
  /** Single-letter state (R, S, D, Z, ...). */
  state: string;
}

/** GET /api/v1/system/resources — one snapshot of host resource usage. The
 * resource monitor polls this every 2s (docs/design.md). */
export interface SystemResources {
  /** Unix epoch seconds. */
  timestamp: number;
  cpu: CpuUsage;
  memory: MemoryUsage;
  /** 1, 5 and 15 minute load average. */
  load_average: [number, number, number];
  process_count: number;
  processes: ResourceProcess[];
  network: NetworkUsage;
  disks: DiskUsage[];
}

/** Request body for POST /api/v1/auth/login. `code` is the TOTP or backup
 * code, sent on the second attempt after `two_factor_required`. */
export interface LoginRequest {
  username: string;
  password: string;
  code?: string;
  /** One-time first-boot code (docs/api.md); required only while no admin exists. */
  init_code?: string;
}

/** POST /api/v1/auth/login and the passkey authenticate/finish response. */
export interface LoginResponse {
  status: "ok" | "two_factor_required";
}

/** One registered WebAuthn credential (docs/api.md, "Passkey"). */
export interface Passkey {
  id: string;
  name: string;
  created_at: number;
  last_used_at?: number;
}

export interface PasskeyList {
  passkeys: Passkey[];
}

/** GET /api/v1/auth/2fa */
export interface TwoFactorStatus {
  enabled: boolean;
  backup_codes_left?: number;
}

/** POST /api/v1/auth/2fa without a code starts enrollment and returns these
 * once; POST with `code` confirms it. */
export interface TwoFactorEnrollment {
  secret: string;
  otpauth_uri: string;
  backup_codes: string[];
}

/** One signed-in browser session. */
export interface Session {
  id: string;
  created_at: number;
  last_seen_at?: number;
  user_agent?: string;
  /** True for the session making this request; it cannot revoke itself here. */
  current: boolean;
}

export interface SessionList {
  sessions: Session[];
}

// ── RBAC (docs/api.md 「权限与角色」, docs/access.md) ──────────────────────

/** One role: builtin (`is_builtin`) or custom (`custom_<name>` id). */
export interface Role {
  id: string;
  name: string;
  label: string;
  is_builtin: boolean;
  /** `["*"]` for super_admin (whole catalog); otherwise the bound names. */
  permissions: string[];
  /** Null on the wire when unset. */
  description?: string | null;
  /** Users bound to this role (list/detail endpoints). */
  user_count?: number;
  created_at?: number;
}

/** GET /api/v1/roles */
export interface RoleList {
  roles: Role[];
}

/** One catalog permission (`<domain>.<resource>.<action>`). */
export interface PermissionEntry {
  name: string;
  resource: string;
  action: string;
  description: string;
}

/** GET /api/v1/permissions — the catalog grouped by domain. */
export interface PermissionDomain {
  domain: string;
  label: string;
  permissions: PermissionEntry[];
}

export interface PermissionCatalog {
  domains: PermissionDomain[];
}

/** POST /api/v1/permissions/check body; omit `user_id` (or use `"me"`) for self. */
export interface PermissionCheckRequest {
  user_id?: string;
  permissions: string[];
}

/** POST /api/v1/permissions/check response. */
export interface PermissionCheckResult {
  allowed: string[];
  denied: string[];
}

/** Compact role reference inside binding and effective-permission bodies. */
export interface UserRoleRef {
  id: string;
  name: string;
  label: string;
  is_builtin?: boolean;
  permissions?: string[];
}

/** GET /api/v1/users/{id}/roles */
export interface UserRoleList {
  user_id: string;
  roles: UserRoleRef[];
}

/** GET /api/v1/users/{id}/effective-permissions (`me` = the caller). */
export interface EffectivePermissions {
  user_id: string;
  roles: Array<{ id: string; name: string; label: string }>;
  /** true for super_admin: `permissions` is the full catalog. */
  wildcard: boolean;
  permissions: string[];
  /** Reserved explicit denials; always empty in v0.2. */
  denied_permissions: string[];
}

/** One append-only permission-audit entry. */
export interface PermissionAuditEntry {
  id: string;
  at: number;
  actor: string;
  action: string;
  target: string;
  detail: Record<string, unknown>;
  result: "ok" | "failed";
}

/** GET /api/v1/audit/permissions — cursor-paged, newest first. */
export interface PermissionAuditPage {
  items: PermissionAuditEntry[];
  next_cursor?: string | null;
}

/** One device token (CLI or other client); the secret is shown once. */
export interface DeviceToken {
  id: string;
  name: string;
  created_at: number;
  last_used_at?: number;
}

export interface DeviceTokenList {
  tokens: DeviceToken[];
}

export interface DeviceTokenIssued {
  token: DeviceToken;
  /** Shown once on creation; never returned by GET again. */
  secret: string;
}

export type NotificationLevel = "info" | "warning" | "error";

/** GET /api/v1/notifications — one station notification. */
export interface NotificationItem {
  id: string;
  title: string;
  body: string;
  /** Unix epoch seconds. */
  created_at: number;
  read: boolean;
  level?: NotificationLevel;
  /** In-app link to open when the notification is activated. */
  link?: string;
}

export interface NotificationList {
  items: NotificationItem[];
  unread_count: number;
  next_cursor?: string;
}

/** GET /api/v1/system/wallpaper/bing — cached Bing daily wallpaper state. */
export interface BingWallpaperInfo {
  /** Local date of the image, YYYY-MM-DD. */
  date: string;
  resolution: string;
  /** API path of the cached file; null when nothing is cached yet. */
  url: string | null;
  title: string;
  copyright: string;
  copyright_link: string;
  /** Remote Bing image URL the cache was fetched from. */
  source_url: string | null;
  cached: boolean;
  /** Unix epoch seconds of the cached copy; 0 when unknown. */
  cached_at: number;
}

export type WallpaperMediaKind = "image" | "video";

/** POST /api/v1/settings/desktop/wallpaper (multipart) response. */
export interface UploadedWallpaper {
  id: string;
  kind: WallpaperMediaKind;
  /** Original filename, for display only. */
  name: string;
  size_bytes: number;
  /** API path of the stored file. */
  url: string;
  /** API path of the poster frame (videos only). */
  poster_url: string | null;
}

/** GET/PUT /api/v1/system/backup-settings — auto-backup of the whole install. */
export interface BackupSettings {
  /** Whether the daily backup runs automatically. */
  auto_enabled: boolean;
  /** Local time of day the daily backup runs, `HH:MM`. */
  time: string;
}

/** Backup kind, derived by the server from the archive file name prefix. */
export type BackupKind = "daily" | "manual" | "pre-migration" | "pre-restore";

/** One managed `.tar.zst` archive from GET /api/v1/system/backups. */
export interface BackupEntry {
  /** File name inside `<data_dir>/backups/<kind>/`, also the download id. */
  name: string;
  kind: BackupKind | (string & {});
  size: number;
  /** Creation time, unix seconds. */
  created_at: number;
}
