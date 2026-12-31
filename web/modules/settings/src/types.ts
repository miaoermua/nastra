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
  addresses: string[];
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

/** GET /api/v1/network/certificates */
export interface Certificate {
  domain: string;
  issuer: string;
  expires_at: number;
  auto_renew: boolean;
  acme: boolean;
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
  role: "admin" | "user" | (string & {});
  two_factor_enabled: boolean;
  created_at: number;
}

export interface AccountList {
  users: Account[];
}
