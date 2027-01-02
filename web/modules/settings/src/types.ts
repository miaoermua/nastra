// Wire types for the v0.2 settings endpoints (docs/api.md, "设置与主机状态").
// Eventually these come from the generated OpenAPI client like the types in
// @nastra/api; until then they mirror the documented shapes by hand.

/** GET /api/v1/storage/disks — one block device plus its SMART summary. */
export interface Disk {
  id: string;
  /** Kernel device path, e.g. /dev/sda. */
  path: string;
  model: string;
  serial?: string;
  size_bytes: number;
  transport?: string;
  smart: SmartInfo;
}

export interface SmartInfo {
  health: "passed" | "failed" | "unknown";
  temperature_c?: number;
  power_on_hours?: number;
}

export type SmartHealth = SmartInfo["health"];
export type SmartPowerState = "active" | "standby" | "sleep" | "unknown";

/** GET /api/v1/storage/disks/{name}/smart — parsed SMART attribute row. */
export interface SmartAttribute {
  id: number;
  name: string;
  value: number;
  worst: number;
  threshold: number;
  when_failed?: string;
  raw_value: number;
  raw: string;
  prefailure: boolean;
}

export interface SmartSelfTest {
  kind: string;
  status: string;
  passed?: boolean;
  lifetime_hours?: number;
}

export interface SmartIssue {
  code: string;
  severity: "warning" | "error" | (string & {});
  message: string;
}

/** Full parsed SMART report (smartctl -j -n standby -a). */
export interface SmartDetail {
  health: SmartHealth;
  power_state: SmartPowerState;
  model_name?: string;
  model_family?: string;
  serial_number?: string;
  firmware_version?: string;
  capacity_bytes?: number;
  rotation_rate_rpm?: number;
  form_factor?: string;
  protocol?: string;
  smart_available?: boolean;
  smart_enabled?: boolean;
  temperature_c?: number;
  power_on_hours?: number;
  power_cycle_count?: number;
  critical_warning?: number;
  percentage_used?: number;
  available_spare?: number;
  available_spare_threshold?: number;
  media_errors?: number;
  unsafe_shutdowns?: number;
  error_log_count?: number;
  smartctl_exit_status?: number;
  attributes: SmartAttribute[];
  self_tests: SmartSelfTest[];
  messages: string[];
  issues: SmartIssue[];
}

/** GET /api/v1/storage/disks/{name}/smart */
export interface DiskSmart {
  name: string;
  path: string;
  model: string;
  size_bytes: number;
  rotational: boolean;
  smart: SmartDetail;
}

export type StorageArrayKind = "mdadm" | "zfs" | "btrfs" | (string & {});

/** GET /api/v1/storage/arrays — software RAID / ZFS pool / btrfs pool. */
export interface StorageArray {
  id: string;
  name: string;
  kind: StorageArrayKind;
  level?: string;
  state: string;
  members: string[];
  size_bytes: number;
}

/** GET /api/v1/storage/filesystems — mounted or mountable filesystems. */
export interface Filesystem {
  device: string;
  mountpoint: string;
  fstype: string;
  size_bytes: number;
  used_bytes: number;
  mounted: boolean;
}

/** GET /api/v1/storage/format/status — format backend availability (docs/api.md "格式化"). */
export interface FormatStatus {
  /** `ready` (the host can format) or `unmanaged` (recorded state, not an error). */
  status: "ready" | "unmanaged" | (string & {});
  /** Whether nastra-web runs as root. */
  privileged: boolean;
  /** Filesystem types the host can create (mkfs commands available). */
  supported_types: string[];
  /** Short reason, present for `unmanaged`. */
  reason?: string;
}

/** POST /api/v1/storage/format/plan */
export interface FormatPlan {
  plan_id: string;
  expires_at: number;
  action: string;
  device: string;
  fstype: string;
  label?: string | null;
  steps: Array<{ description: string; operation: string }>;
  impact: string;
  fingerprint: string;
}

/** POST /api/v1/storage/format/apply */
export interface FormatApplyResult {
  ok: boolean;
  job_id: string;
  device: string;
  fstype: string;
  formatted: boolean;
}

/** GET /api/v1/modules/sync/rules — rule list from the sync endpoints (docs/api.md). */
export interface SyncRule {
  id: string;
  name: string;
  source: string;
  target: { kind: "local" | "remote"; path?: string; host?: string };
  delete_extra: boolean;
  last_run_at?: number;
  last_result?: string;
}

/** GET /api/v1/network/interfaces */
export interface Vlan {
  id: number;
  name: string;
}

export interface NetworkInterface {
  name: string;
  state: string;
  mac?: string;
  /** All addresses (IPv4 first, then IPv6), same entries as ipv4 + ipv6. */
  addresses: string[];
  /** IPv4 addresses (iproute2 addr_info family "inet"). */
  ipv4: string[];
  /** IPv6 addresses (iproute2 addr_info family "inet6"). */
  ipv6: string[];
  vlans: Vlan[];
}

/** GET /api/v1/network/firewall */
export interface FirewallRule {
  name: string;
  port?: string;
  protocol?: string;
  allowed: boolean;
}

export interface FirewallStatus {
  backend: string;
  rules: FirewallRule[];
}

/** GET /api/v1/network/certificates — active certificate metadata. */
export type CertSource = "self_signed" | "imported" | (string & {});

export interface Certificate {
  source: CertSource;
  domain: string;
  issuer: string;
  not_before: number;
  expires_at: number;
  days_left: number;
  auto_renew: boolean;
  dns_names: string[];
  ip_addresses: string[];
  /** SHA-256 of the device CA certificate (self-signed only). */
  ca_fingerprint?: string;
}

export interface CertificateList {
  certificates: Certificate[];
}

/** One listener slot from GET /api/v1/network/tls. */
export interface TlsListenerSlot {
  state: "running" | "disabled" | "error" | (string & {});
  addr: string;
  error?: string;
}

/** GET/PUT /api/v1/network/tls. */
export interface TlsStatus {
  https_enabled: boolean;
  redirect_enabled: boolean;
  http_listen: string;
  https_listen: string;
  http_port: number;
  https_port: number;
  listeners: {
    https: TlsListenerSlot;
    redirect_http: TlsListenerSlot;
    redirect_https: TlsListenerSlot;
  };
  certificate?: Certificate;
}

/** GET /api/v1/network/proxy */
export interface ProxySettings {
  http_proxy?: string;
  https_proxy?: string;
  no_proxy: string[];
}

/** GET /api/v1/shares — one protocol row (SMB or NFS). */
export type ShareProtocolId = "smb" | "nfs" | (string & {});

export type ShareStatusKind = "enabled" | "disabled" | "unmanaged";

export interface ShareProtocol {
  protocol: ShareProtocolId;
  status: ShareStatusKind;
  /** Resolved systemd unit, present for enabled/disabled. */
  service?: string;
  /** Distro package hints, present for unmanaged. */
  packages?: string[];
  /** Short reason, present for unmanaged. */
  reason?: string;
}

/** POST /api/v1/shares/{protocol}/plan */
export interface SharePlan {
  plan_id: string;
  expires_at: number;
  steps: Array<{ description: string; operation: string }>;
  impact: string;
}

/** GET /api/v1/auth/users — Nastra accounts (docs/access.md). */
export interface Account {
  id: string;
  username: string;
  /** Legacy coarse role; kept for v0.1 clients (docs/api.md). */
  role: "admin" | "user" | (string & {});
  /** RBAC role ids bound to the account (additive field, may be absent). */
  roles?: string[];
  two_factor_enabled: boolean;
  created_at: number;
}

export interface AccountList {
  users: Account[];
}

/* ── 电源管理（docs/api.md「电源管理与 SMART」） ─────────────────────────── */

/** One cpufreq policy from GET /api/v1/system/cpupower. */
export interface CpuFrequencyPolicy {
  policy: string;
  cpus: number[];
  governor: string;
  available_governors: string[];
  current_freq_khz: number;
  min_freq_khz: number;
  max_freq_khz: number;
  hw_min_freq_khz: number;
  hw_max_freq_khz: number;
  available_frequencies_khz?: number[];
  energy_performance_preference?: string;
  available_epp?: string[];
}

/** GET/PUT /api/v1/system/cpupower. */
export interface CpuPowerInfo {
  available: boolean;
  scaling_driver?: string;
  boost?: boolean;
  policies: CpuFrequencyPolicy[];
}

/** PUT /api/v1/system/cpupower body (all fields optional, at least one). */
export interface CpuPowerUpdate {
  governor?: string;
  min_freq_khz?: number;
  max_freq_khz?: number;
  energy_performance_preference?: string;
  boost?: boolean;
}

export type PowerProfileKey = "performance" | "balanced" | "powersave";

/** GET/PUT /api/v1/system/power/profile. */
export interface PowerProfileResponse {
  profile: PowerProfileKey | (string & {});
  label: string;
  cpupower?: CpuPowerInfo;
}

export type DiskPowerState = "active" | "standby" | "sleep" | "unknown";

/** One disk row from GET /api/v1/storage/sleep. */
export interface DiskSleepDisk {
  name: string;
  path: string;
  model: string;
  size_bytes: number;
  rotational: boolean;
  state: DiskPowerState;
  supported: boolean;
}

/** GET/PUT /api/v1/storage/sleep. */
export interface DiskSleepPolicy {
  enabled: boolean;
  idle_minutes: number;
  disks: DiskSleepDisk[];
}

/** GET /api/v1/power/status. */
export interface PowerStatus {
  status: "ready" | "unmanaged" | (string & {});
  reboot: boolean;
  shutdown: boolean;
  reboot_required: boolean;
  reason?: string;
}

export interface PowerPlanStep {
  description: string;
  operation: string;
}

export interface PowerChecklist {
  sync_tasks: string[];
  temp_mounts: string[];
  share_clients: string[];
  pending_jobs: string[];
  login_sessions: string[];
  reboot_required: boolean;
}

/** POST /api/v1/power/{reboot,shutdown}/plan. */
export interface PowerPlan {
  plan_id: string;
  expires_at: number;
  action: string;
  target: string;
  steps: PowerPlanStep[];
  impact: string;
  checklist: PowerChecklist;
  fingerprint: string;
}
