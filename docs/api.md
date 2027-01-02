# API 约定

Web、CLI 和独立的客户端都只使用这套 API，没有私有接口。

## 协议

| 类型 | 用途 |
|---|---|
| REST + JSON | 查询与操作，前缀 `/api/v1` |
| SSE | 日志、任务进度、状态变化 |
| WebSocket | 终端、虚拟机控制台 |

## 第一版接口

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/v1/auth/login` | 登录 |
| POST | `/api/v1/auth/logout` | 退出 |
| GET | `/api/v1/system` | 主机名、发行版、内核、运行时间 |
| GET | `/api/v1/system/resources` | 主机资源快照：CPU、内存、负载、进程列表（资源监视器每 2 秒轮询） |
| GET | `/api/v1/modules` | 模块及状态 |
| PATCH | `/api/v1/modules/{id}` | 启用、禁用、切换 Provider |
| * | `/api/v1/modules/{id}/...` | 转发给对应模块；未启用时返回 `MODULE_DISABLED` |
| GET | `/api/v1/modules/services/units` | systemd 服务列表 |
| GET | `/api/v1/modules/services/units/{name}` | 服务详情 |
| POST | `/api/v1/modules/services/units/{name}/{action}` | `start`、`stop`、`restart`、`enable`、`disable` |
| GET | `/api/v1/modules/logs/entries` | 查询日志，支持 `unit`、`kernel`、`priority`、`since`、`cursor` |
| GET | `/api/v1/modules/logs/stream` | 实时日志（SSE） |
| GET | `/api/v1/jobs/{id}` | 任务状态 |
| GET | `/api/v1/events` | 全局事件（SSE） |
| GET | `/api/v1/settings/external-urls/{module_id}` | 外部服务已保存的地址 |
| PUT | `/api/v1/settings/external-urls/{module_id}` | 保存外部服务的内网/外网地址（仅 `external` Provider 的模块，管理员） |
| GET | `/api/v1/modules/files/roots` | 允许的根目录列表 |
| GET | `/api/v1/modules/files/entries` | 列目录（分页） |
| GET | `/api/v1/modules/files/download` | 下载文件（流式） |
| POST | `/api/v1/modules/files/upload` | 上传文件 |

文件端点细节见「文件模块」；拷贝、移动与同步端点见各小节（远程同步目标尚未实现，返回 `501`）。

## 长任务

立即返回 `202` 和 `job_id`，进度走 SSE。任务状态存入数据库，断线重连后可以继续查看。

日志订阅在服务端共享：一个 journald 读取分发给多个客户端，缓冲区有界，慢客户端丢弃或降级，客户端断开自动退订。不给每个窗口起一个 `journalctl` 进程。

## 危险操作

以下操作必须走计划流程，其他操作直接执行：

- 格式化（见「格式化」）
- 回滚或删除快照（尚未实现）
- 系统升级（尚未实现）
- 从备份恢复（目前为 CLI 离线流程，见 [CLI](cli.md)）
- 安全重启与关机（见「安全重启与关机」）
- 分区、创建或修改存储空间（尚未实现，见[计划](plan.md)）

流程：

1. `POST <操作路径>/plan` 返回步骤、影响、`plan_id` 和过期时间（10 分钟）。服务端同时记录受影响资源的指纹，例如磁盘序列号、分区表、快照 ID。
2. `POST /api/v1/plans/{plan_id}/apply` 执行。执行前重新计算指纹，不一致或已过期则返回 `PLAN_STALE`，需要重新生成计划。

直接调用需要计划的操作时返回 `PLAN_REQUIRED`。

## 模块开关

`PATCH /api/v1/modules/{id}` 只接受一个字段：

```json
{ "enabled": true }
```

- `enabled: true` 启用模块：启动后端路由、在桌面显示；`false` 禁用：停止任务、断开连接、桌面不显示。
- Provider 切换 **v0.1 不做**，请求体不接受 `provider` 字段；切换能力随后续模块加入。
- 条件不满足（`unavailable`）的模块拒绝启用，返回 `MODULE_UNAVAILABLE`。
- CLI 的 `nastra module enable/disable <id>` 就是这个接口，见 [CLI](cli.md)。

## 文件模块（v0.1）

文件模块的所有路径都以根目录条目为起点：`path` 参数是 `<root-id>/<相对路径>`，相对路径不允许以 `/` 开头、不允许 `..`。服务端按[安全模型](security.md)的规则解析（allowed-dirs 条目为根，`openat2` + `RESOLVE_BENEATH`），越界一律返回 `PATH_NOT_ALLOWED`。

文件模块 `unavailable`（典型原因是 allowed-dirs 为空）时，所有文件端点返回 `503` + `MODULE_UNAVAILABLE`，附原因；这与「模块已启用但主机条件不满足」是同一条路径。已启用但被用户禁用的模块返回 `MODULE_DISABLED`（转发规则，见上表）。

### 根目录列表

`GET /api/v1/modules/files/roots`

```json
{
  "roots": [
    { "id": "docs", "path": "/home/alma/Documents", "display_name": "文档", "writable": true },
    { "id": "data", "path": "/mnt/data", "display_name": "数据", "writable": false }
  ]
}
```

`id` 是条目在 `/etc/nastra/files/allowed-dirs` 中的标识，客户端只拿 `id` 和相对路径拼 `path` 参数，真实绝对路径不暴露给普通用户。

### 列目录

`GET /api/v1/modules/files/entries?path=<root-id/相对路径>&cursor=&limit=&sort=`

| 参数 | 说明 |
|---|---|
| `path` | 根为空时列根目录内容；省略根路径部分即列根 |
| `cursor` | 上一页返回的游标，首页省略 |
| `limit` | 默认 200，上限 1000 |
| `sort` | `name`（默认）、`mtime`、`size`；升序 |

```json
{
  "entries": [
    { "name": "notes", "kind": "dir", "size": 4096, "mtime": "2026-12-30T08:00:00Z" },
    { "name": "report.pdf", "kind": "file", "size": 102400, "mtime": "2026-12-29T12:00:00Z" }
  ],
  "next_cursor": "..."
}
```

`next_cursor` 为空表示没有更多。目录按名称排序时游标即「最后一个名称」，翻页期间目录被改动时以新状态为准，不做快照。

### 下载

`GET /api/v1/modules/files/download?path=<root-id/相对路径>`

流式返回文件内容，带 `Content-Disposition: attachment; filename="..."`。

- 支持 `Range` 请求（`206 Partial Content`），大文件和断点续传都靠它。
- 目标是目录时返回 `INVALID_REQUEST`。
- 下载不改变文件；权限不足（用户未映射或映射用户无读权限）返回 `FORBIDDEN`。

### 上传

`POST /api/v1/modules/files/upload`

用 `multipart/form-data`，不做原始流上传——单请求单文件，简化错误处理和大小限制。

| 部分 | 说明 |
|---|---|
| `path` | 目标目录 `<root-id/相对路径>`，目录必须已存在 |
| `conflict` | `rename`（默认，自动加序号）或 `fail`（同名报 `TARGET_EXISTS`） |
| `file` | 文件内容 |

- 大小上限 4 GiB（单文件），超限中断并返回 `UPLOAD_TOO_LARGE`；上限由配置控制，v0.1 不开放修改。
- 服务端先写同目录下的临时文件（`.nastra-upload-<随机后缀>`），写完 `fsync` 再改名，客户端永远看不到半截文件。改名失败清理临时文件并返回 `INTERNAL`。
- 成功返回 `201` 和最终文件名（`rename` 策略下可能带序号）：

```json
{ "name": "report (1).pdf", "size": 102400, "mtime": "2026-12-31T10:00:00Z" }
```

- 目标目录不可写返回 `FORBIDDEN`；越界返回 `PATH_NOT_ALLOWED`。
- 上传是同步操作，不包成 Job；超大文件走分片上传是后续版本的事，v0.1 不做。

## 拷贝、移动与同步

方案见[模块与 Provider](modules.md)的「文件拷贝与移动」「同步」。远程同步目标尚未实现，相关请求返回 `501 NOT_IMPLEMENTED`。

### 拷贝与移动

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/v1/files/copy` | 拷贝到目标目录，`202` + `{ "job_id": "...", "status": "queued" }` |
| POST | `/api/v1/files/move` | 同盘 rename，跨盘转拷贝，同上 |

请求体：`{ "source": "<root-id/相对路径>", "target": "<root-id/相对路径>", "conflict": "rename|fail|overwrite" }`。源和目标都必须在 allowed-dirs 内，跨模块根拷贝按两条根分别校验。拷贝执行 rsync、移动执行 rename，进度走 `job.progress`。

### 同步规则

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/storage/sync` | 规则列表（含上次成功时间与结果） |
| POST | `/api/v1/storage/sync` | 新建规则 |
| PATCH | `/api/v1/storage/sync/{id}` | 修改规则 |
| DELETE | `/api/v1/storage/sync/{id}` | 删除规则 |
| POST | `/api/v1/storage/sync/{id}/plan` | 生成同步计划（`--dry-run --itemize-changes`） |
| POST | `/api/v1/storage/sync/{id}/apply` | 消费计划并作为 Job 执行同步 |

规则 CRUD 同时挂在 `/api/v1/modules/sync/rules` 作为兼容别名。

规则的字段：

```json
{
  "id": "backup-docs",
  "name": "文档备份",
  "source": "docs/",
  "target": { "kind": "local", "path": "data/docs" },
  "delete_extra": false
}
```

- `target.kind` 为 `local`（allowed-dirs 内目录）或 `remote`（`{ "host": "...", "path": "...", "key_id": "..." }`，ssh 密钥由管理员管理，API 不接收、不返回密钥内容）。
- `delete_extra: true` 才允许删除 target 端多余文件，默认 `false`。
- plan 返回 `plan_id`、过期时间（10 分钟）和 itemize 摘要：

```json
{
  "plan_id": "...",
  "expires_at": "...",
  "itemize": { "add": 12, "update": 3, "delete": 0, "sample": [">f+++++++++ notes/a.txt", ".f+++++++++ notes/b.txt"] }
}
```

- apply 走 `POST /api/v1/storage/sync/{id}/apply`（请求体带 `plan_id`），返回 `202` + Job。计划过期或规则指纹变化返回 `PLAN_STALE`。
- 目前只有手动触发，没有定时端点；调度模型定稿后另加。

## 通知（v0.2）

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/notifications` | 当前用户的通知，支持 `limit`、`cursor`、`unread`（`true` 只看未读）；返回 `{ "items": [...], "unread_count": 42, "next_cursor"?: "..." }` |
| PATCH | `/api/v1/notifications/{id}/read` | 标记一条已读 |
| POST | `/api/v1/notifications/read-all` | 全部标记已读 |
| DELETE | `/api/v1/notifications` | 清空当前用户的通知 |
| GET | `/api/v1/notifications/stream` | SSE 推送，事件名 `notification.new`，`data` 为单条通知的 JSON |

通知条目：

```json
{ "id": "...", "title": "任务完成", "body": "system.upgrade 已完成", "created_at": 1798700000, "read": false, "level": "info", "link": "/app/services" }
```

`level` 取 `info` / `warning` / `error`，`link` 可选，指向站内页面。客户端在收到 `notification.new` 后把条目插入列表顶部并更新未读数；未读计数以服务端 `unread_count` 为准。带 `link` 的条目在抽屉里可点击（标题或「查看」），点击会标记已读并导航到该站内地址（例如硬盘健康告警的 `/app/settings/storage?disk=sda` 会直接打开该盘的 SMART 详情子页）。

**硬盘健康告警**：后端每 30 分钟用 `smartctl -j -n standby -a` 检查所有可访问的物理盘（休眠盘不会被唤醒）；整体健康失败、ATA 属性降到阈值或 `when_failed`、NVMe 严重警告 / 介质错误 / 备用块不足 / 寿命告急、自检失败或 SMART 读取失败时，通过本通知渠道给每个管理员账号各发一条 `error`/`warning` 通知（`link` 指向该盘的 SMART 子页）；问题状态签名变化才再次通知，恢复时发 `info`。状态签名存在 `settings` 表的 `storage.smart_alert_state`，重启后不重复告警；处于 standby/sleep 或没有 `/dev` 设备节点的盘会被跳过（容器只看到宿主 sysfs 时不误报）。

## 资源快照

`GET /api/v1/system/resources` 返回采样时刻的资源快照，供资源监视器轮询：

```json
{
  "timestamp": 1798700000,
  "cpu": { "total_percent": 12.5, "per_core": [10.0, 15.0], "temperature_c": 45.0 },
  "memory": {
    "total_bytes": 16777216000,
    "used_bytes": 4194304000,
    "available_bytes": 12000000000,
    "free_bytes": 2000000000,
    "buffers_bytes": 500000000,
    "cached_bytes": 10000000000,
    "swap_total_bytes": 536870912,
    "swap_used_bytes": 10485760,
    "swap_devices": [
      {
        "name": "/dev/zram0",
        "kind": "zram",
        "size_bytes": 536870912,
        "used_bytes": 10485760,
        "priority": 5,
        "comp_algorithm": "lz4",
        "orig_data_size": 30408704,
        "compressed_data_size": 8388608,
        "mem_used_total": 10485760
      }
    ]
  },
  "load_average": [0.42, 0.31, 0.25],
  "process_count": 184,
  "processes": [
    { "pid": 1, "ppid": 0, "name": "systemd", "user": "root", "cpu_percent": 0.0, "memory_bytes": 12582912, "state": "S" }
  ],
  "network": {
    "rx_bytes_per_sec": 60.0,
    "tx_bytes_per_sec": 0.0,
    "rx_total_bytes": 123456789,
    "tx_total_bytes": 9876543,
    "interfaces": [
      { "name": "eth0", "rx_bytes_per_sec": 60.0, "tx_bytes_per_sec": 0.0, "rx_total_bytes": 123456789, "tx_total_bytes": 9876543 }
    ]
  },
  "disks": [
    {
      "name": "sda",
      "model": "QEMU HARDDISK",
      "size_bytes": 34359738368,
      "temperature_c": null,
      "busy_percent": 3.5,
      "read_bytes_per_sec": 0.0,
      "write_bytes_per_sec": 0.0,
      "mountpoints": ["/"]
    }
  ]
}
```

- `processes` 是平铺列表，客户端按 `ppid` 建树；父进程不在列表里的作为根。
- `memory.used_bytes` = 总量 − 空闲 − 缓冲 − 缓存（缓存含可回收 slab），因此 `used_bytes + buffers_bytes + cached_bytes + free_bytes == total_bytes`；`available_bytes` 仍是内核 `MemAvailable`（可回收内存，不等于 free）供兼容参考。数据来源 `/proc/meminfo`。
- `memory.swap_devices` 是 `/proc/swaps` 中每项活跃交换空间的明细：`kind` 为 `file`（swap 文件）、`partition`（swap 分区）、`zram` 或 `other`，含 `name`、`size_bytes`、`used_bytes`、`priority`。zram 设备附带 `/sys/block/<name>` 的 `comp_algorithm`（当前生效算法）、`orig_data_size`、`compressed_data_size`、`mem_used_total`（含元数据的实际占用），非 zram 时这些字段省略。
- `cpu.temperature_c` 为尽力而为的 CPU 封装温度（sysfs hwmon / thermal zone），拿不到时为 `null`。
- `network` 聚合所有非回环、非虚拟网桥接口的吞吐；速率是相对上一次快照的差值，首次采样为 0。
- `disks` 每个物理整盘一项（不含 loop/ram/dm/md 等虚拟设备）：`busy_percent` 来自 `/proc/diskstats` 的 `io_ticks` 增量（0–100），读写速率为扇区计数增量；`temperature_c` 来自 sysfs（拿不到为 `null`）；`mountpoints` 是该盘或其分区的挂载点（`/` 即系统盘）。
- 数据来源是 `sysinfo` 加 `/proc`、`/sys` 读取，是快照而不是精确的瞬间利用率。
- 端点只读，不要求计划流程。资源监视器与桌面小组件共用同一个前端轮询源（`useResourceFeed`）读取此端点。

## 设置页端点

设置各节读取的主机状态端点，均已实现。

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/storage/disks` | `{ "disks": [{ "id", "path", "model", "serial"?, "size_bytes", "transport"?, "smart": { "health": "passed" \| "failed" \| "unknown", "temperature_c"?, "power_on_hours"? } }] }` |
| GET | `/api/v1/storage/disks/{name}/smart` | 单块物理盘的完整解析 SMART 报告（见「电源管理与 SMART」）；`name` 为内核设备名（如 `sda`、`nvme0n1`） |
| GET | `/api/v1/storage/arrays` | `{ "arrays": [{ "id", "name", "kind", "level"?, "state", "members", "size_bytes" }] }`，`kind` 为 `mdadm`／`zfs`／`btrfs` |
| GET | `/api/v1/storage/filesystems` | `{ "filesystems": [{ "device", "mountpoint", "fstype", "size_bytes", "used_bytes", "mounted" }] }`；合并 `findmnt`（已挂载，含用量）与 `lsblk`（识别出文件系统但未挂载的分区/LVM/整盘，`mounted: false`、`used_bytes: 0`），伪文件系统（proc/tmpfs/overlay/squashfs 等）按 fstype 黑名单过滤 |
| GET | `/api/v1/network/interfaces` | `{ "interfaces": [{ "name", "state", "mac"?, "addresses": ["192.168.1.10/24"], "ipv4": ["192.168.1.10/24"], "ipv6": ["fe80::1/64"], "vlans": [{ "id", "name" }] }] }`；`addresses` 是 v4+v6 平铺列表（v4 在前），`ipv4`/`ipv6` 按 `ip -j addr show` 的 `addr_info[].family`（`inet`/`inet6`）分类；数据来自 `ip -j -d addr show`（`-d` 才带 `linkinfo`，VLAN id 取自 `linkinfo.info_data.id`，VLAN 子接口同时出现在自己的行和父接口的 `vlans` 里） |
| GET | `/api/v1/network/firewall` | `{ "backend", "rules": [{ "name", "port"?, "protocol"?, "allowed" }] }` |
| GET | `/api/v1/network/certificates` | `{ "certificates": [{ "source", "domain", "issuer", "not_before", "expires_at", "days_left", "auto_renew", "dns_names", "ip_addresses", "ca_fingerprint"? }] }`，详见「证书与 TLS」 |
| GET | `/api/v1/network/proxy` | `{ "http_proxy"?, "https_proxy"?, "no_proxy": ["localhost", ".lan"] }` |

没有 DDNS 端点：Nastra 不做 DDNS（见[设计规范](design.md)）。同步规则沿用上文「拷贝、移动与同步」里的 `/api/v1/storage/sync`。

## 备份与恢复

备份是完整的 `.tar.zst` 归档：数据库快照（`nastra.db`）、`/etc/nastra` 配置目录（`config/…`）、证书目录（`certs/…`）和 `manifest.json`（格式版本、类别、创建时间、Nastra 版本、schema 版本、数据库 sha256、条目清单）。文件落在 `<data_dir>/backups/` 下的 `daily/`（每日与手动）、`pre-migration/`、`pre-restore/`，文件名前缀 `nastra-daily-` / `nastra-manual-` / `nastra-pre-migration-` / `nastra-pre-restore-`，保留 7 / 10 / 5 份。

权限：读取与下载用 `system.backup.read`（普通用户可读），改设置、立即备份与删除用 `system.backup.manage`（仅管理员，写操作需 `x-nastra-csrf`）；写操作记录审计日志。自动备份开关与时间存在 `settings` 表的 `backup.auto_enabled`（默认 `true`）与 `backup.time`（默认 `03:00`，本地时间）。**恢复不在 Web API 里**：它是覆盖数据的维护操作，仍走 CLI 离线流程（见 [CLI](cli.md)）。

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/system/backup-settings` | `{ "auto_enabled": true, "time": "03:00" }`；`time` 为 24 小时制本地时间 `HH:MM` |
| PUT | `/api/v1/system/backup-settings` | 请求体 `{ "auto_enabled"?, "time"? }`，至少一个；`time` 必须是 `HH:MM`（`00:00`–`23:59`），否则 `400 INVALID_REQUEST` 且不写入任何字段；返回更新后的完整设置（同 GET） |
| GET | `/api/v1/system/backups` | `[{ "name", "kind", "size", "created_at" }]`，覆盖 `daily` / `pre-migration` / `pre-restore` 三个目录，按 `created_at` 倒序；`kind` 由文件名前缀得出：`daily` / `manual` / `pre-migration` / `pre-restore` |
| POST | `/api/v1/system/backups` | 立即写一份手动归档（不写 plan、不改动已有备份），`201` 返回新建归档的条目 `{ "name", "kind": "manual", "size", "created_at" }` |
| GET | `/api/v1/system/backups/{name}/download` | 下载归档本体，`Content-Type: application/zstd`、`Content-Disposition: attachment; filename="<name>"`；`name` 必须是受管目录里真实存在的归档文件名，其他名字一律 `404 NOT_FOUND`（不接受路径分隔符或 `..`） |
| DELETE | `/api/v1/system/backups/{name}` | 删除一份受管归档，`name` 校验同上；返回 `{ "ok": true }`，不存在时 `404 NOT_FOUND` |

自动备份：`nastra-web` 内的后台任务每 30 秒检查一次——`backup.auto_enabled` 为真、本地时间已到 `backup.time`、且当天（本地日期）还没有 `nastra-daily-*` 归档时写一份，每天最多一份；进程在设定时间没运行时，启动后的第一次检查会补做。手动归档（`nastra-manual-*`）不算作当天的每日备份。

## 证书与 TLS

默认使用设备 CA（ECDSA P-256，10 年）签发服务器证书（825 天），启动时自动生成，剩余不足 30 天或本机接口地址变化时自动重签；也可以导入自己的证书。设备 CA 的生成、续签与文件约定见 [配置布局](config.md)「证书目录」。

权限：读取用 `system.network.read`（普通用户可读），写入用 `system.network.manage`（仅管理员，需 `x-nastra-csrf`）；写操作记录审计日志。切换证书、开关 HTTPS/跳转都无需重启，立即生效。

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/network/certificates` | 当前生效证书的元数据：`{ "certificates": [{ "source": "self_signed" \| "imported", "domain", "issuer", "not_before", "expires_at", "days_left", "auto_renew", "dns_names": [...], "ip_addresses": [...], "ca_fingerprint"? }] }`；`ca_fingerprint` 为设备 CA 证书的 SHA-256（仅自签时提供）；尚无证书时会先生成自签证书 |
| GET | `/api/v1/network/certificates/ca` | 下载设备 CA 证书 PEM（`application/x-pem-file`，`Content-Disposition: attachment; filename="nastra-device-ca.crt"`）；没有设备 CA 时 `404` |
| POST | `/api/v1/network/certificates/import` | 请求体 `{ "cert": "<PEM>", "key": "<PEM>" }`；校验证书与私钥配对、可解析后保存为 `imported.crt`/`imported.key` 并立即启用，返回 `{ "ok": true, "certificate": {...} }`；输入无效返回 `400 INVALID_REQUEST` |
| POST | `/api/v1/network/certificates/self-signed` | 请求体可选 `{ "regenerate": true }`；切回自签证书（删除导入文件）或重新签发自签服务器证书（设备 CA 不变），返回 `{ "ok": true, "certificate": {...} }` |
| GET | `/api/v1/network/tls` | HTTPS 与跳转状态：`{ "https_enabled", "redirect_enabled", "http_listen", "https_listen", "http_port", "https_port", "listeners": { "https", "redirect_http", "redirect_https" }, "certificate"? }`，每个 listener 为 `{ "state": "running" \| "disabled" \| "error", "addr", "error"? }` |
| PUT | `/api/v1/network/tls` | 请求体 `{ "https_enabled"?, "redirect_enabled"? }`，至少一个；落库并立即启停监听，返回更新后的完整状态（同 GET）。开启 HTTPS 前会确保证书就绪；跳转仅在 HTTPS 开启时生效，端口被占用时该跳转 listener 为 `error`，不影响主服务 |

## 电源管理与 SMART

权限：读取用 `system.power.read` / `storage.disks.read`（普通用户可读），写入用 `system.power.manage`（仅管理员，需 `x-nastra-csrf`）。CPU 调频直接读写内核 cpufreq sysfs（与 `cpupower` 相同的接口，不需要安装 linux-tools）；磁盘待机状态与休眠通过 `smartctl`。

### CPU 调频（cpupower）

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/system/cpupower` | 当前 cpufreq 状态：`available`、`scaling_driver`?、`boost`?（True=开启加速）、`policies[]`（`policy`、`cpus`、`governor`、`available_governors`、`current_freq_khz`、`min_freq_khz`、`max_freq_khz`、`hw_min_freq_khz`、`hw_max_freq_khz`、`available_frequencies_khz`?、`energy_performance_preference`?、`available_epp`?） |
| PUT | `/api/v1/system/cpupower` | 请求体字段全部可选但至少一个：`governor`、`min_freq_khz`、`max_freq_khz`、`energy_performance_preference`、`boost`；对所有 policy 统一生效，返回更新后的完整状态（同 GET） |

- 校验先行：未知 governor / EPP、频率超出硬件范围（`hw_min_freq_khz..=hw_max_freq_khz`）、`min > max`、主机不支持 boost 或 EPP 都返回 `400 INVALID_REQUEST`，不会写入任何文件；主机没有 cpufreq 返回 `503 UNSUPPORTED`；写 sysfs 失败返回 `502 INTERNAL`。
- 同时改上下限时按「先抬高上限再抬下限 / 先降下限再降上限」的顺序写，保证中间状态始终满足 `min <= max`。频率单位均为 kHz。
- 每次修改写一条 `tracing` 审计日志。

### 电源模式（power profile）

把 CPU 调频参数打包成三档预设，一键切换：

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/system/power/profile` | `{ "profile": "performance" \| "balanced" \| "powersave", "label": "性能优先" \| "平衡" \| "省电" }`；未保存过或值非法时回退 `balanced` |
| PUT | `/api/v1/system/power/profile` | 请求体 `{ "profile": "performance" \| "balanced" \| "powersave" }`，换算成 `CpuPowerUpdate` 后走与 cpupower 相同的校验与写入，成功后保存到 `settings` 表的 `power.profile`；返回 `{ "profile", "label", "cpupower" }`（`cpupower` 同 GET cpupower） |

- `performance`：governor `performance`、上限取各 policy 的最高硬件频率、EPP `performance`、开启 boost。
- `balanced`：governor 优先 `schedutil`（不可用时 `ondemand`）、频率区间不变、EPP `balance_performance`、开启 boost。
- `powersave`：governor `powersave`、下限取各 policy 的最低硬件频率、EPP `power`、关闭 boost。
- 校验失败 / 主机无 cpufreq 的错误码与 cpupower 一致。

### 磁盘休眠

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/storage/sleep` | `{ "enabled", "idle_minutes", "disks": [{ "name", "path", "model", "size_bytes", "rotational", "state": "active" \| "standby" \| "sleep" \| "unknown", "supported" }] }`；`state` 用 `smartctl -n standby` 探测，**不会唤醒休眠盘** |
| PUT | `/api/v1/storage/sleep` | `{ "enabled": bool, "idle_minutes": 1..=1440 }`（两个字段都必填，未知字段拒绝），保存到 `settings` 表的 `storage.disk_sleep` 并立即生效；返回同 GET |
| POST | `/api/v1/storage/disks/{name}/sleep` | 立即让一块可休眠盘（`rotational=true` 且有 `/dev/<name>`）进入待机：`smartctl -j -s standby,now /dev/<name>`；成功返回 `{ "ok": true, "name", "state": "standby", "requested_at" }` |

- `enabled=true` 时后台任务每 15 秒读取 `/proc/diskstats` 的整盘读/写扇区计数，按 `idle_minutes` 计算每块 rotational 盘的连续空闲时间；达到阈值后执行 `smartctl -s standby,now`（失败 60 秒后才重试）。有新的读写即重置计时并从待机状态标记为活跃（普通文件访问本身就会唤醒磁盘，无需显式唤醒命令）。
- 只处理 rotational 盘且要求 `/dev/<name>` 存在；NVMe / SSD 跳过。修改策略会重置所有计时器，不会在刚开启时立即休眠。磁盘按 `smartctl -n standby` 的 JSON 消息判定待机/休眠，避免探测把盘转起来；`GET /api/v1/storage/disks` 与 `/storage/smart` 的 SMART 摘要同样改为 `smartctl -j -n standby -a`，不会因打开设置页而唤醒休眠盘。
- 错误：未知盘 `404 INVALID_REQUEST`；非 rotational 盘 `409 INVALID_REQUEST`；设备节点缺失 `503 UNSUPPORTED`；`smartctl` 失败 `502 INTERNAL`。

### SMART 详情

`GET /api/v1/storage/disks/{name}/smart` 返回：

```json
{
  "name": "sda",
  "path": "/dev/sda",
  "model": "ST4000VX015-3CU1",
  "size_bytes": 4000787030016,
  "rotational": true,
  "smart": {
    "health": "passed",
    "power_state": "active",
    "model_name": "ST4000VX015-3CU1",
    "serial_number": "ZL1ABC",
    "firmware_version": "CV01",
    "capacity_bytes": 4000787030016,
    "rotation_rate_rpm": 5980,
    "form_factor": "3.5 inches",
    "protocol": "ATA",
    "smart_available": true,
    "smart_enabled": true,
    "temperature_c": 36,
    "power_on_hours": 1000,
    "power_cycle_count": 42,
    "error_log_count": 0,
    "attributes": [
      { "id": 5, "name": "Reallocated_Sector_Ct", "value": 100, "worst": 100, "threshold": 10, "raw_value": 0, "raw": "0", "prefailure": true }
    ],
    "self_tests": [],
    "messages": [],
    "issues": []
  }
}
```

- `power_state` 为 `active` / `standby` / `sleep` / `unknown`。盘在休眠时（`standby`/`sleep`）不会唤醒，`attributes`、`self_tests` 为空，`messages` 保留 smartctl 的待机提示。
- ATA 盘带 `attributes`（失败时含 `when_failed`）与 `self_tests`；NVMe 盘带 `critical_warning`、`percentage_used`、`available_spare`、`available_spare_threshold`、`media_errors`、`unsafe_shutdowns`。
- `issues[]` 是从解析结果推导的问题列表 `{ "code", "severity": "warning" | "error", "message" }`：`health_failed`、`attribute_failing`、`attribute_failed`、`attribute_prefailure`、`critical_warning`、`nvme_media_errors`、`nvme_spare_low`、`nvme_endurance`、`self_test_failed`、`smart_unavailable`、`smart_read_failed`。后端健康监控与通知就是基于同一份解析结果（见「通知」）。
- 未知盘 `404 INVALID_REQUEST`；设备节点缺失或无法读取 SMART `503 UNSUPPORTED`。

## 安全重启与关机

整机重启与关机。执行一律走 systemd-logind 的 D-Bus 接口（`Manager.Reboot("scheduled")` / `Manager.PowerOff("scheduled")`，agent 的 zbus 连接），**绝不 shell 调用 `systemctl`**，也不写 `/proc/sys/requested`。权限：`system.power.read`（普通用户可读状态），`system.power.manage`（仅管理员，写操作校验 `x-nastra-csrf`）。

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/power/status` | `{ "status": "ready" \| "unmanaged", "reboot": true \| false, "shutdown": true \| false, "reboot_required": true \| false, "reason"? }` |
| POST | `/api/v1/power/reboot/plan` | 空请求体 → `{ "plan_id", "expires_at", "action": "power.reboot", "steps", "impact", "checklist", "fingerprint" }` |
| POST | `/api/v1/power/reboot/apply` | `{ "plan_id" }` → `{ "ok": true, "job_id", "action", "scheduled": true, "unmounted": [...] }` |
| POST | `/api/v1/power/shutdown/plan` | 同上，`action: "power.shutdown"` |
| POST | `/api/v1/power/shutdown/apply` | 同上 |

状态词汇（与「挂载与卸载」一致）：`ready` 表示目标单元已加载（`systemctl show reboot.target -p LoadState` 等）且 logind 处于 active；`unmanaged` 是**已记录的状态，不是错误**——GET 始终返回 200 并附 `reason`，plan/apply 返回 `409` + `UNSUPPORTED`。

计划阶段的安全检查清单（本功能的核心价值；快照全部进指纹）：

| 检查项 | 探针 | 计划时的处理 |
|---|---|---|
| 活动 rsync/同步任务 | 扫 `/proc/<pid>/comm` 为 `rsync` 的进程 | **硬阻止**：返回 409，不生成计划；v1 不提供强制选项（已拍板，先安全） |
| `/mnt/*` 临时挂载 | 解析 `/proc/self/mountinfo` | 计划列出，apply 时**强制 umount**（已拍板）；任一 umount 失败即中止重启 |
| 共享客户端（SMB/NFS 连接） | `/proc/net/tcp{,6}` 中 445/2049 的 established 连接 | 列入 checklist，不阻止（重启会断开其会话） |
| systemd job 队列 | `systemctl list-jobs` | 列入 checklist，不阻止 |
| 登录会话 | `loginctl list-sessions` | 列入 checklist，不阻止 |
| reboot-required | `/run/reboot-required`（或 `/var/run/...`）存在 | 列入 checklist 与 impact 说明 |

计划 → 确认（TTL 10 分钟，见「危险操作」）：

- 指纹取能力标志与全部清单项的内容快照：`reboot:<reboot.target>:<poweroff.target>:<logind>:<reboot-required>:<sync>:<mounts>:<clients>:<jobs>:<sessions>`（shutdown 同格式，前缀 `shutdown:`）。plan 与 apply 之间任一项变化（新挂载、新客户端接入、reboot-required 出现等）都使 apply 返回 `409` + `PLAN_STALE`，需重新生成计划。
- apply 重跑清单并复核指纹；rsync 硬阻止在消费计划之前触发，被拒请求不消耗计划。action 不符返回 `400 INVALID_REQUEST`，未知或已消费的 plan 返回 `404`。
- 执行顺序：逐个 umount 临时挂载（任一失败 → Job 记失败、返回 `502` + `INTERNAL`，中止重启）→ logind 调度重启/关机 → Job（`power.reboot` / `power.shutdown`，target `host`）记成功。实际重启的顺序与落盘由 systemd/内核保证；Nastra 的价值在 plan 阶段的安全检查清单与审批。
- 可选保护期：agent 的 logind 后端另外实现了 `Manager.Inhibit`（delay/block/lock/shutdown）与释放；v1 的重启/关机流程不启用它，留给后续的保护期（如备份进行中）使用。

## 共享

SMB 与 NFS 的协议开关，只切换发行版自带的 systemd 单元（Debian/Ubuntu 为 `smbd.service`，Fedora/openSUSE/Arch 为 `smb.service`；NFS 为 `nfs-server.service`）。Nastra 不安装软件包，也不改写 `smb.conf` 或 `/etc/exports`。权限：`shares.read`（普通用户可读），`shares.write`（仅管理员）。

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/shares` | `{ "protocols": [{ "protocol": "smb", "status": "enabled" \| "disabled" \| "unmanaged", "service"?, "packages"?, "reason"? }] }` |
| POST | `/api/v1/shares/{protocol}/plan` | `{ "enabled": true \| false }` → `{ "plan_id", "expires_at", "steps": [{ "description", "operation" }], "impact" }` |
| POST | `/api/v1/shares/{protocol}/apply` | `{ "plan_id" }` → `{ "ok": true, "job_id", "protocol": { …同 GET 中单条… } }` |

状态词汇：

- `enabled`：后端已安装且 systemd 单元处于 `active`，`service` 为解析出的单元名。
- `disabled`：后端已安装但单元未激活。
- `unmanaged`：**已记录的状态，不是错误**——能力探针（`sharing.samba` / `sharing.nfs`）报不可用，即后端未安装（Nastra 不会代装），或找不到候选单元。GET 始终返回 200，附发行版包提示（`packages`，如 `samba`）和英文 `reason`；未安装时没有 `service` 字段。

切换必须走计划 → 确认两步（见「危险操作」，TTL 10 分钟）：

- 请求计划时若协议处于 `unmanaged`，返回 `409` + `UNSUPPORTED`，message 写明缺少的包（如 `samba is not installed; install one of: samba`）——这是有意的拒绝，不是 500。
- 请求计划时若协议已处于目标状态（对已启用请求启用、对已禁用请求禁用），返回 `409` + `INVALID_REQUEST`，确认对话框始终描述一次真实的变更。
- 计划指纹取自实时协议状态（`{protocol}:{status}`），计划与 apply 之间状态被其他途径改动则返回 `PLAN_STALE`。
- apply 前 `GET /api/v1/shares` 重算指纹；用错协议的 plan 返回 `400 INVALID_REQUEST`；未知或已消费的 plan 返回 `404 INVALID_REQUEST`。
- enable 执行 `enable <unit>` 然后 `start <unit>`，disable 执行 `stop` 然后 `disable`；结果记入 Job（`shares.enable` / `shares.disable`），成功后广播 `unit.changed`。systemd 后端失败的错误映射与服务端点相同（`Failed` → 502、`Unsupported` → 503、单元不存在 → 404）。

## 挂载与卸载

块设备的挂载与卸载。挂载必然经过 util-linux 的 `mount`/`umount` 命令，结果用 `findmnt --json` 校验；Nastra 不自己调用 `mount(2)`，也**不写 `/etc/fstab`**。权限：`storage.disks.read`（普通用户可读），`storage.disks.write`（仅管理员）。

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/storage/mount` | `{ "status": "ready" \| "unmanaged", "privileged": true \| false, "reason"?, "packages"? }` |
| POST | `/api/v1/storage/mount/plan` | `{ "device": "/dev/sdb1", "mountpoint"?, "options"? }` → `{ "plan_id", "expires_at", "action": "storage.mount", "device", "mountpoint", "fstype", "options", "steps", "impact", "fingerprint" }` |
| POST | `/api/v1/storage/mount/apply` | `{ "plan_id", "device", "mountpoint"?, "options"? }` → `{ "ok": true, "job_id", "device", "mountpoint", "fstype", "mounted": true }` |
| POST | `/api/v1/storage/unmount/plan` | `{ "mountpoint": "/mnt/data" }` → `{ "plan_id", "expires_at", "action": "storage.unmount", "device", "mountpoint", "fstype", "steps", "impact", "fingerprint" }` |
| POST | `/api/v1/storage/unmount/apply` | `{ "plan_id", "mountpoint" }` → `{ "ok": true, "job_id", "device", "mountpoint", "fstype", "mounted": false }` |

状态词汇（与「共享」一致）：

- `ready`：能力探针 `storage.mount` 可用，且 `nastra-web` 进程是 root 并持有 `CAP_SYS_ADMIN`（`/proc/self/status` 的 `Uid:` 有效 uid 为 0、`CapEff:` 第 21 位为 1）。
- `unmanaged`：**已记录的状态，不是错误**。命令缺失时 `reason` 写明 `mount command is not available` 并附发行版包提示（`packages`，如 `util-linux`）；权限不足时 `reason` 写明 `insufficient privileges: nastra-web is not running as root`，没有 `packages`。GET 始终返回 200；plan/apply 返回 `409` + `UNSUPPORTED`，message 为 reason，有包提示时追加 `; install one of: …`。

挂载策略：

- 挂载点固定为 `/mnt/<name>`：单层路径，字符集 `[A-Za-z0-9._-]`，不接受 `.`/`..`，不接受结尾斜杠，长度不超过 64 字符；`/mnt` 之外的根和嵌套路径一律拒绝。
- 不指定 `mountpoint` 时按设备推导：`/mnt/<label>`，标签清洗后为空（例如中文标签）则用 `/mnt/<uuid>`，两者都没有则用设备名（如 `/mnt/sdb1`）。清洗规则：非 `[A-Za-z0-9._-]` 字符替换为 `-`，折叠连续 `-`，去掉首尾的 `-` 与 `.`。
- 设备必须是 `/dev/` 下的路径（允许 `/dev/sdb1`、`/dev/mapper/vg-lv`、`/dev/disk/by-uuid/…`），不含 `..`，不以 `/` 结尾。
- 挂载选项只接受白名单：`ro rw noatime nodiratime noexec nosuid nodev sync async relatime lazytime`。空列表按 `["rw"]`；既没给 `ro` 也没给 `rw` 时追加 `rw`；`ro` 与 `rw` 同时出现返回 `400`。
- 挂载点目录必须不存在或为空目录：非空目录或不是目录返回 `409 INVALID_REQUEST`（挂载会遮住原有文件）。目录不存在时 apply 先建目录（plan 里是 `mkdir` 步骤），命令失败或校验不通过时再删掉。
- 设备必须识别出文件系统（`fstype` 为空返回 `409`）；设备已挂载、或挂载点已被占用，返回 `409 INVALID_REQUEST`。

计划 → 确认（见「危险操作」，TTL 10 分钟）：

- plan 把 `device`、`mountpoint`、`fstype`、归一化后的 `options` 与实时状态一起放进指纹（`mount:<device>:<fstype>:<mountpoint>:<options>:unmounted|mounted`、`unmount:<mountpoint>:<device>:<fstype>:mounted`），响应原样带出 `device`/`mountpoint`/`fstype`/`fingerprint`。
- apply 重新提交同一份 payload 并重新校验（plan 只在指纹里，没有侧表）：设备、挂载点、选项或实时状态任一变化都会让指纹不同，返回 `409` + `PLAN_STALE`；未知或已消费的 plan 返回 `404 INVALID_REQUEST`；action 或 target 与 plan 不符返回 `400 INVALID_REQUEST`。
- 挂载执行 `mount -t <fstype> -o <options> -- <device> <mountpoint>`，卸载执行 `umount -- <mountpoint>`；结果记入 Job（`storage.mount` 的目标是设备，`storage.unmount` 的目标是挂载点）。
- 校验以 `findmnt` 为准：挂载后必须能在该挂载点查到同一设备（btrfs 子卷 `/dev/sda1[/sub]` 视为 `/dev/sda1`）。命令报成功但查不到时**主动补偿**：先 `umount`（必要时删掉新建的目录），Job 记失败并返回 `502` + `INTERNAL`（`mount verification failed`）；卸载后挂载点仍在，同样返回 `502` + `INTERNAL`（`unmount verification failed`）。
- 错误映射：`mount`/`umount` 非零退出或超时 → `502` + `INTERNAL`（卸载的 message 提示挂载点可能正被占用），Job 记失败并带上原因；`lsblk`/`findmnt` 不可用或输出不可解析 → `503` + `UNSUPPORTED`；请求体非法 → `400` + `INVALID_REQUEST`。
- **已记录的决定：只做临时挂载。** 不写 `/etc/fstab`，不持久化，卸载或重启后挂载消失；需要开机自动挂载时由用户自行配置 fstab。

## 格式化

块设备的格式化（v0.2 已实现）。格式化是破坏性操作，走计划流程（见「危险操作」），权限 `storage.disks.write`（仅管理员），写操作校验 `x-nastra-csrf`。格式化必然经过 `wipefs -a` 清除旧签名，再经过 `mkfs.<fstype>` 创建文件系统；Nastra 不自己写裸设备镜像。

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/storage/format/status` | `{ "status": "ready" \| "unmanaged", "privileged": true \| false, "supported_types": ["ext4", …], "reason"? }` |
| POST | `/api/v1/storage/format/plan` | `{ "device": "/dev/sdb1", "fstype": "ext4", "label"?, "confirm": "sdb1" }` → `{ "plan_id", "expires_at", "action": "storage.format", "device", "fstype", "label", "steps", "impact", "fingerprint" }` |
| POST | `/api/v1/storage/format/apply` | `{ "plan_id", "device", "fstype", "label"?, "confirm": "sdb1" }` → `{ "ok": true, "job_id", "device", "fstype", "formatted": true }` |

状态词汇（与「挂载与卸载」一致）：

- `ready`：进程是 root，且至少一个 `mkfs` 命令可用（`mkfs.ext4` / `mkfs.xfs` / `mkfs.btrfs` / `mkfs.vfat`）。
- `unmanaged`：**已记录的状态，不是错误**。权限不足时 `reason` 写明 `nastra-web is not running as root`；没有任何 mkfs 时 `reason` 写明 `no mkfs command is available`。GET 始终返回 200；plan/apply 返回 `409` + `UNSUPPORTED`。

格式化策略（兜底规则，参考公开实践，见 docs/acknowledgments.md）：

- **二次确认**：`confirm` 必须等于设备名（如 `sdb1`），不匹配返回 `400 INVALID_REQUEST`。plan 与 apply 都要求，apply 重新校验。
- **只读设备拒绝**：内核 ro 标志（`/sys/block/<dev>/ro` 为 1）或写保护的 USB 设备返回 `409 INVALID_REQUEST`（`device is read-only or write-protected`）。只读文件系统上的 mkfs 会半途失败或损坏设备，绝不尝试。
- **USB 设备额外规则**（外接设备策略）：容量低于 1 GB 拒绝（`device is smaller than the minimum format size`）；USB 且容量低于最小值视为仍在初始化（`device is still initializing`）。
- **休眠盘不唤醒**：电源状态用 `smartctl -n standby` 探测（退出码 2 表示待机），待机/睡眠盘拒绝（`device is asleep; formatting must not wake it`），绝不为了格式化而 spin-up。
- **系统盘拒绝**：设备挂载了 `/`（或与根文件系统源相同）返回 `409`（`device carries the system filesystem`）。
- **已挂载拒绝**：设备或其分区有挂载点返回 `409`（`device is mounted; unmount it before formatting`）。
- **设备身份防漂移**：plan 时记录序列号与容量，apply 时重新读取并比对；设备重新编号（`/dev/sdb` → `/dev/sdc`）或序列号/容量变化会让指纹不同，返回 `409` + `PLAN_STALE`。

计划 → 确认（TTL 10 分钟）：

- plan 把 `device`、`fstype`、`label` 与实时状态（序列号、容量、挂载、ro 标志）一起放进指纹（`format:<device>:<size>:<serial>:<fstype>:<label>:<mounted|unmounted>:<ro|rw|unknown>`），响应原样带出 `device`/`fstype`/`label`/`fingerprint`。
- apply 重新提交同一份 payload 并重新校验：设备、类型、标签或实时状态任一变化都会让指纹不同，返回 `409` + `PLAN_STALE`；未知或已消费的 plan 返回 `404 INVALID_REQUEST`；action 或 target 与 plan 不符返回 `400 INVALID_REQUEST`。
- 执行 `wipefs -a -- <device>` 然后 `mkfs.<fstype> [-L <label>] -- <device>`；结果记入 Job（`storage.format` 的目标是设备）。wipefs 或 mkfs 非零退出/超时 → `502` + `INTERNAL`（`format failed`），Job 记失败并带上原因。
- 标签校验：可打印 ASCII、无控制字符、最多 32 字符；不合法返回 `400`。
- 支持的文件系统类型白名单：`ext4`、`xfs`、`btrfs`、`vfat`；其它类型返回 `400`（`unsupported filesystem type`），不盲目转发给 mkfs。

## MCP（`/mcp`）

MCP 端点和 REST API 由同一个 `nastra-web` 进程提供（同一份 8088 / 8443 监听），**不需要单独的服务或单独的二进制**。

| 项目 | 说明 |
|---|---|
| 地址 | `https://<host>:8443/mcp`（HTTP 监听 `http://<host>:8088/mcp` 同样可用） |
| 传输 | streamable HTTP：一个 URL，客户端 `POST` JSON-RPC；**无状态**，服务端不分配 `Mcp-Session-Id`，`GET` 返回 `405`（该端不推送服务端通知），响应是 `application/json` |
| 认证 | `Authorization: Bearer <设备令牌>`（见「设备令牌、会话与账号」）。**只认设备令牌**：Cookie 会话返回 `401`；不校验 `x-nastra-csrf`，bearer 客户端自己签每个请求 |
| 权限 | `mcp.tools.invoke`（按有效权限计算，`super_admin` 通配）。缺权限返回 `403` + `FORBIDDEN`，消息 `permission mcp.tools.invoke required` |
| OAuth | 不需要，也不实现 |
| 审计 | 每次工具调用一行 `audit: mcp tool call`（工具名、设备、类型、调用者用户名），随 journald 走 |

请求头要求与 MCP 规范一致：`Content-Type: application/json`，`Accept: application/json, text/event-stream`（两者都要列）。错误响应分两层：

- **HTTP 层**（`401` / `403` / `405`）：与其它端点相同的错误体 `{ "code", "message", "request_id" }`。
- **工具层**（`result.isError: true`）：文本 `<tool> failed (<HTTP 状态码>): <消息>`，消息与 REST 端点同一句话，例如 `format_plan failed (400): filesystem type btrfs is not supported on this host; supported: ext4, xfs`。

### 工具

| 工具 | 参数 | 说明 |
|---|---|---|
| `format_plan` | `{ "device": "/dev/sdb1", "fstype": "ext4", "label"? }` | 只读：校验并生成计划。返回文本 JSON `{ "ok": true, "message", "plan": { "plan_id", … }, "requires_confirmation": true }`，`plan` 的结构与 `POST /api/v1/storage/format/plan` 的响应完全相同 |
| `format_apply` | `{ "plan_id", "device", "fstype", "label"?, "confirmed": true }` | 破坏性：执行计划。`confirmed` 不为 `true` 时直接返回 `isError: true` + 文本 `requires_confirmation: Operation requires explicit user confirmation. Set confirmed=true to proceed.`，不产生任何副作用 |

两个工具和 REST 处理器共用同一份实现（`crates/web/src/router/format.rs`），因此「格式化」一节里的全部规则（后端状态、二次确认、只读 / 休眠 / 系统盘 / 已挂载拒绝、指纹校验、`PLAN_STALE`、Job 记录）对 MCP 调用同样生效。MCP 侧的 `confirm` 令牌由工具用设备名（`/dev/sdb1` 的 `sdb1`）自动填入；`confirmed=true` 只是调用方确认，服务端仍独立复核权限、计划指纹与 `confirm` 令牌，计划一次性消费。

### 客户端配置

Claude Code / OpenCode 一类客户端按标准 streamable HTTP 服务器配置，把设备令牌放进请求头即可，不需要走 OAuth：

```json
{
  "mcpServers": {
    "nastra": {
      "type": "http",
      "url": "https://nas.local:8443/mcp",
      "headers": { "Authorization": "Bearer nst-…" }
    }
  }
}
```

令牌在 `POST /api/v1/auth/device-tokens` 创建（或 `nastra login` 自动创建），只显示一次，可单独吊销：吊销后该客户端的下一次请求就是 `401`。自签证书的 NAS 需要客户端信任该证书（或先把 TLS 证书换成受信签发）。

## 壁纸（v0.3）

桌面壁纸由外壳渲染，选用哪个来源写在客户端设置存储 `settings.appearance.wallpaper`（见[设计规范](design.md)「壁纸」）。该设置为浅色与深色模式共用。服务端负责 Bing 每日图片的抓取与缓存、上传文件的存储与文件服务。以下端点都要求已登录；`POST` 端点校验 `x-nastra-csrf`（与所有写操作相同）。

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/system/wallpaper/bing` | 当前 Bing 缓存状态、版权信息与文件地址；`resolution` 查询参数取 `1920x1080`（默认）或 `3840x2160` |
| POST | `/api/v1/system/wallpaper/bing/refresh` | 立即抓取并更新缓存，返回与 GET 相同的结构；可带 `resolution` |
| GET | `/api/v1/system/wallpaper/file/{name}` | 读取缓存或上传的壁纸文件，支持单个 `Range` 请求 |
| POST | `/api/v1/settings/desktop/wallpaper` | `multipart/form-data` 上传图片或视频壁纸 |

### Bing 每日壁纸

`nastra-web` 启动时拉取 `https://cn.bing.com/HPImageArchive.aspx?format=js&idx=0&n=1`，下载 1920x1080 图片到 `/var/lib/nastra/wallpapers/bing-<date>.jpg`，之后每日 04:00（本地时间）自动更新。版权与标题存在同目录的 `bing-<date>.json`；超过 7 天的缓存文件在更新时清理。3840x2160 是单独的缓存文件 `bing-<date>-uhd.jpg`，只在收到带 `resolution=3840x2160` 的刷新请求时抓取。

`GET /api/v1/system/wallpaper/bing` 响应：

```json
{
  "date": "2026-12-31",
  "resolution": "1920x1080",
  "url": "/api/v1/system/wallpaper/file/bing-2026-12-31.jpg",
  "title": "再见，2026！",
  "copyright": "跨年夜午夜的大本钟，伦敦，英格兰 (© oversnap/Getty Images)",
  "copyright_link": "https://www.bing.com/search?q=…",
  "source_url": "https://cn.bing.com/th?id=OHR.LondonNYE_ZH-CN5407461757_1920x1080.jpg",
  "cached": true,
  "cached_at": 1798718927
}
```

- `cached: false` 且 `url: null` 表示当天该分辨率还没有缓存（首次启动尚未抓到或抓取失败），客户端回落到纯色并在稍后重试查询；`copyright`、`title` 可能仍是空串或上一份元数据。
- `POST …/bing/refresh` 抓取失败返回 `502` + `INTERNAL`（`message` 说明原因），已有缓存不受影响。
- `resolution` 不是上面两个值时返回 `400` + `INVALID_REQUEST`。

### 壁纸文件

`GET /api/v1/system/wallpaper/file/{name}` 只服务 Nastra 自己生成的文件名（`bing-<date>.jpg`、`bing-<date>-uhd.jpg`、`user-<uuid>.<ext>`、`user-<uuid>.poster.jpg`），其他名字一律 `404` + `SERVICE_NOT_FOUND`。响应带 `Content-Type` 与 `Accept-Ranges: bytes`，支持单个 `bytes=start-end` 区间（`206 Partial Content` + `Content-Range`），供视频背景循环与拖动。

### 上传壁纸

`POST /api/v1/settings/desktop/wallpaper`，`multipart/form-data`，单请求单文件：

| 部分 | 说明 |
|---|---|
| `file` | 图片或视频内容；其他命名的部分会被忽略 |

- 格式按文件头识别：图片 jpg／png／webp／avif（单文件 ≤ 50MB），视频 mp4／webm／ogv（单文件 ≤ 200MB）。扩展名只用于展示，存储路径由服务端生成。
- 服务端按块流式写入同目录临时文件（`.upload-<随机>.part`），边写边校验类型与大小：类型不认识立即 `400` + `INVALID_REQUEST`，超过上限立即中止并返回 `413` + `UPLOAD_TOO_LARGE`，临时文件被删除。校验通过后 `rename` 为 `user-<uuid>.<ext>`。
- 视频会用 ffmpeg 抓取一帧生成 `user-<uuid>.poster.jpg`；主机没有 ffmpeg 时 `poster_url` 为 `null`，不影响视频本身。

成功返回 `201`：

```json
{
  "id": "7451389a7a944861a85463271ba4edc8",
  "kind": "video",
  "name": "loop.mp4",
  "size_bytes": 22298,
  "url": "/api/v1/system/wallpaper/file/user-7451389a7a944861a85463271ba4edc8.mp4",
  "poster_url": "/api/v1/system/wallpaper/file/user-7451389a7a944861a85463271ba4edc8.poster.jpg"
}
```

`kind` 取 `image` 或 `video`；`name` 是去掉路径与控制字符的原始文件名，仅用于显示。缺少 `file` 部分返回 `400` + `INVALID_REQUEST`。

## 错误

```json
{ "code": "SERVICE_NOT_FOUND", "message": "service foo.service not found", "request_id": "..." }
```

客户端根据 `code` 判断和翻译，不解析 `message`。

| code | 含义 |
|---|---|
| `MODULE_DISABLED` | 模块被禁用或未启用，操作被转发拒绝 |
| `MODULE_UNAVAILABLE` | 模块条件不满足，尝试启用时返回 |
| `PLAN_REQUIRED` | 操作需要走计划流程 |
| `PLAN_STALE` | 计划过期或资源指纹已变化 |
| `SERVICE_NOT_FOUND` | 模块、服务或任务不存在 |
| `UNAUTHORIZED` / `FORBIDDEN` | 未认证 / 权限不足 |
| `INVALID_REQUEST` | 请求体或参数非法 |
| `INTERNAL` | 服务器内部错误（无 JSON `code` 的非正常响应兜底） |
| `UNSUPPORTED` | 该主机不具备此能力 |
| `RATE_LIMITED` | 认证尝试过于频繁 |
| `TWO_FACTOR_REQUIRED` | 账号启用了 2FA，请求缺少或带错了 `code`（登录响应用 `status: "two_factor_required"` 表达第一步，不抛错） |
| `NOT_IMPLEMENTED` | 端点属于尚未实现的后续功能（如远程同步目标），HTTP `501` |
| `PATH_NOT_ALLOWED` | 路径越出 allowed-dirs 条目、含 `..` 或指向不存在的路径，HTTP `403` |
| `FILE_NOT_FOUND` | 请求的文件或目录不存在，HTTP `404` |
| `UPLOAD_TOO_LARGE` | 上传超过单文件大小上限，HTTP `413` |
| `TARGET_EXISTS` | 上传时 `conflict: "fail"` 且目标同名文件已存在，HTTP `409` |

`PATH_NOT_ALLOWED` 覆盖「路径不合法」和「路径越权」两种情况，客户端不需要区分；服务端对两者都写审计。文件端点的认证与其他端点相同：Web Cookie + CSRF、设备令牌，见「认证」。

## 认证

- **Web**：HttpOnly + SameSite Cookie，写操作校验 CSRF。
- **CLI 与其他客户端**：每台设备一个令牌，可单独吊销。
- **本机 CLI**：可走 Unix Socket，用对端 UID 鉴权。
- **MCP 端点**（`/mcp`）：内嵌在 `nastra-web` 里，只接受设备令牌 `Authorization: Bearer`，且要求权限 `mcp.tools.invoke`；不认 Cookie、不校验 CSRF、没有 OAuth。工具与传输细节见下文「MCP（`/mcp`）」一节。

### 登录与 2FA

`POST /api/v1/auth/login`，请求体 `{ "username", "password", "code"?, "init_code"? }`：

- 账号数据库为空（首次启动）时走初始化流程：携带正确的 `init_code`（见[安装](setup.md)首次启动）和密码，创建管理员账号 `admin` 并立即登录；初始化码一次性使用，成功后作废。`init_code` 错误或缺失返回 `401`。

- 账号未启用 2FA：成功返回 `200` + `{ "status": "ok" }`，同时下发会话 Cookie。
- 账号启用 2FA 且请求没带 `code`：返回 `200` + `{ "status": "two_factor_required" }`，**不建立会话**；客户端显示验证码输入框后带上 `code`（TOTP 6 位码或备用码）重试。
- 凭证错误返回 `401` + `UNAUTHORIZED`；尝试过于频繁返回 `429` + `RATE_LIMITED`。

### Passkey（WebAuthn）

| 方法 | 路径 | 说明 |
|---|---|---|
| POST | `/api/v1/auth/passkey/register/start` | 已登录用户注册 passkey：`{ "name" }` → `{ "challenge_id", "options" }`，`options` 用 WebAuthn JSON 映射（二进制字段 base64url 编码） |
| POST | `/api/v1/auth/passkey/register/finish` | `{ "challenge_id", "name", "credential" }` → 新建的 Passkey |
| POST | `/api/v1/auth/passkey/authenticate/start` | 未登录认证：`{}` → `{ "challenge_id", "options" }` |
| POST | `/api/v1/auth/passkey/authenticate/finish` | `{ "challenge_id", "credential" }` → 与登录相同的 `{ "status": "ok" | "two_factor_required" }` |
| GET | `/api/v1/auth/passkeys` | 当前用户的 passkey 列表 `{ "passkeys": [{ "id", "name", "created_at", "last_used_at"? }] }` |
| PATCH | `/api/v1/auth/passkeys/{id}` | 重命名 `{ "name" }` |
| DELETE | `/api/v1/auth/passkeys/{id}` | 删除 |

`challenge` 一次性有效，由服务端保存到 finish 校验；过期或不匹配返回 `INVALID_REQUEST`。`credential` 是浏览器 `registration`/`authentication` 响应的 JSON（`id`、`rawId`、`type`、`response`、`clientExtensionResults`）。账号启用了 2FA 时，passkey 认证成功仍需 `code`，流程与密码登录相同。

使用前提两条：①浏览器只在安全上下文（HTTPS 或 localhost）里提供 WebAuthn，纯 HTTP 访问（如 LAN IP + 8088）无法添加，界面会直接提示改用 HTTPS；②服务端默认启用，仅当 `NASTRA_PASSKEYS_DISABLED` 设为 truthy 时关闭，此时所有 passkey 端点返回 `PASSKEY_NOT_SUPPORTED`（错误消息会点名该变量）。relying party 标识与允许的 origin 默认从请求 `Host` 派生，需要固定时设 `NASTRA_PASSKEY_RP_ID` / `NASTRA_PASSKEY_ORIGINS`。

### 2FA（TOTP）

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/auth/2fa` | `{ "enabled", "backup_codes_left"? }` |
| POST | `/api/v1/auth/2fa` | 不带 `code`（请求体 `{}`）：开始启用，返回 `{ "secret", "otpauth_uri", "backup_codes" }`，此时 2FA **尚未生效**；带 `{ "code" }`：确认启用并返回当前状态 |
| DELETE | `/api/v1/auth/2fa` | 停用 2FA 并作废所有备用码 |

`otpauth_uri` 只在客户端本地生成二维码，不发给第三方。备用码每个只能用一次。

### 设备令牌、会话与账号

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/auth/device-tokens` | 当前用户的设备令牌 `{ "tokens": [{ "id", "created_at" }] }`，令牌值不出现在列表里 |
| POST | `/api/v1/auth/device-tokens` | `{ "name" }` → `{ "token", "id", "name" }`，`token` 只返回这一次 |
| DELETE | `/api/v1/auth/device-tokens/{id}` | 吊销，立即生效 |

设备令牌通过 `Authorization: Bearer <token>` 认证所有端点，与浏览器 Cookie 并列；令牌以 SHA-256 摘要落库。`nastra login` 会自动创建并保存本机令牌。
| GET | `/api/v1/auth/sessions` | 当前用户的浏览器会话 `{ "sessions": [{ "id", "created_at", "last_seen_at"?, "user_agent"?, "current" }] }` |
| DELETE | `/api/v1/auth/sessions/{id}` | 终止会话；当前会话不能通过它终止（返回 `INVALID_REQUEST`） |
| GET | `/api/v1/auth/users` | 账号列表 `{ "users": [{ "id", "username", "role", "roles", "two_factor_enabled", "created_at" }] }`，仅管理员；`roles` 为角色 id 数组，旧 `role` 字段保留：含 `super_admin`/`admin` 时为 `admin`，否则为 `user` |

Passkey、2FA、设备令牌与会话端点都要求已登录，普通用户只能操作自己的记录。

登录成功/失败、模块启停等通用审计目前是 `nastra-web` 的结构化日志行（tracing），随 journald 走；权限变更审计已落库，见[权限与角色](access.md)与「权限与角色（RBAC）」的审计端点。

## 权限与角色（RBAC，v0.2）

角色是权限集合，用户可绑多个角色取并集；预置角色 `super_admin`、`admin`、`operator`、`viewer` 不可删除，自定义角色 `id` 为 `custom_<name>`。模型、权限矩阵与隐含规则见[权限与角色](access.md)。本章端点除 `POST /api/v1/permissions/check` 查自己与 `GET /api/v1/users/{id}/effective-permissions` 查自己外，都需要 `users.manage`。

角色对象：

```json
{
  "id": "custom_ops_readonly",
  "name": "ops_readonly",
  "label": "只读运维",
  "is_builtin": false,
  "permissions": ["system.services.read", "logs.read"],
  "description": "查看服务和日志",
  "user_count": 2,
  "created_at": 1798700000
}
```

- `super_admin` 的 `permissions` 固定返回 `["*"]`，表示权限目录全部；其他角色返回展开后的权限名数组。
- `{id}` 在用户端点里是账号标识（即 `/api/v1/auth/users` 返回的 `id`）；`me` 解析为当前用户。

### 角色管理

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/roles` | 角色列表（含权限集合、是否预置、用户数） |
| POST | `/api/v1/roles` | 创建自定义角色 `{name, label, permissions[], description}` → `201` + 角色对象 |
| GET | `/api/v1/roles/{id}` | 角色详情 |
| PATCH | `/api/v1/roles/{id}` | 更新；预置角色仅可改 `label`/`description` |
| DELETE | `/api/v1/roles/{id}` | 删除；仅自定义且无用户引用，成功返回 `204` |

- `name` 匹配 `^[a-z][a-z0-9_]{1,31}$`，不能与预置角色或已有角色重名，冲突返回 `409` + `ROLE_NAME_TAKEN`。
- `permissions` 里的权限名必须存在于权限目录，否则返回 `400` + `UNKNOWN_PERMISSION`；重复项去重，不接受通配符 `*`。
- PATCH 预置角色时请求体带 `name` 或 `permissions` 返回 `409` + `ROLE_IMMUTABLE`；DELETE 预置角色同样返回 `ROLE_IMMUTABLE`。
- 自定义角色改名时 `id` 跟随新名字（`custom_<name>`），已有用户绑定随迁移。
- DELETE 时仍有用户绑定该角色返回 `409` + `ROLE_IN_USE`，须先把用户迁走。
- 不存在返回 `404` + `NOT_FOUND`。

### 权限目录

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/permissions` | 按 domain 分组返回全部权限（登录即可） |
| POST | `/api/v1/permissions/check` | 批量校验 `{user_id?, permissions[]}` → `{allowed[], denied[]}` |

`GET /api/v1/permissions` 返回：

```json
{
  "domains": [
    {
      "domain": "system",
      "label": "系统服务",
      "permissions": [
        { "name": "system.services.read", "resource": "services", "action": "read", "description": "查看服务列表与状态" },
        { "name": "system.services.manage", "resource": "services", "action": "manage", "description": "启停、重启、启用禁用服务" }
      ]
    }
  ]
}
```

`POST /api/v1/permissions/check`：`user_id` 省略或为 `me` 时查当前用户；查其他用户需要 `users.manage`。按有效权限（含角色并集、隐含规则与显式拒绝）判断，权限目录里不存在的名字一律归入 `denied`，不报错；有任一权限不通过不影响其余项返回。用户不存在返回 `404` + `NOT_FOUND`。

```json
{ "allowed": ["logs.read"], "denied": ["files.write"] }
```

### 用户角色绑定

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/users/{id}/roles` | 用户当前角色列表 |
| POST | `/api/v1/users/{id}/roles` | `{role_ids[]}` 替换用户全部角色绑定 |
| DELETE | `/api/v1/users/{id}/roles/{role_id}` | 移除一个角色，`204` |
| GET | `/api/v1/users/{id}/effective-permissions` | 计算后的有效权限（查自己登录即可，查他人要 `users.manage`） |

- `POST` 是整体替换：未列出的角色被移除。`role_ids` 含 `super_admin` 返回 `409` + `ROLE_IMMUTABLE`；替换后若漏掉初始化管理员的 `super_admin` 也返回 `ROLE_IMMUTABLE`。未知角色 id 返回 `400` + `INVALID_REQUEST`；重复项去重。
- 不允许操作者修改自己的角色绑定（超级管理员也不例外），返回 `400` + `INVALID_REQUEST`。
- `DELETE` 移除 `super_admin` 返回 `409` + `ROLE_IMMUTABLE`；把用户角色清空是允许的，此时用户只剩「已认证即可」的基础操作。移除一个用户并未绑定的角色返回 `404` + `NOT_FOUND`（幂等不成立，显式报错）。
- `effective-permissions` 返回并集计算后的结果，`wildcard: true` 表示 `super_admin` 命中全部权限（此时 `permissions` 为完整目录）：

```json
{
  "user_id": "alice",
  "roles": [
    { "id": "operator", "name": "operator", "label": "运维操作员" },
    { "id": "custom_ops_readonly", "name": "ops_readonly", "label": "只读运维" }
  ],
  "wildcard": false,
  "permissions": ["files.read", "logs.read", "system.services.read"],
  "denied_permissions": []
}
```

- `denied_permissions` 是显式拒绝的预留字段，当前恒为空数组，规则见[权限与角色](access.md)。

### 权限审计

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/audit/permissions` | 权限变更审计，游标分页，可按 `user`、`role`、`action`、`since`、`until` 筛选 |

条目：

```json
{
  "items": [
    {
      "id": "audit_6f1c…",
      "at": 1798700000,
      "actor": "admin",
      "action": "user.roles.replace",
      "target": "alice",
      "detail": { "role_ids": ["operator", "custom_ops_readonly"] },
      "result": "ok"
    }
  ],
  "next_cursor": null
}
```

`action` 取 `role.create`、`role.update`、`role.delete`、`user.roles.assign`、`user.roles.revoke`、`user.roles.replace`；`result` 取 `ok` 或 `failed`（被拒绝的尝试也记录）。`limit` 默认 50、上限 200；游标语义与文件模块一致。审计只追加，不提供修改或删除端点。

### 权限检查

- 本章端点先认证（无会话或令牌无效返回 `401` + `UNAUTHORIZED`），再查权限（不够返回 `403` + `FORBIDDEN`，`details.required` 列出所需权限，`any` 语义：满足其一即可）。
- 权限每次请求现算，角色改动对下一个请求立即生效；服务端不跨请求缓存权限结果。
- 权限到端点的对应关系见[权限与角色](access.md)的「端点与权限对应」。

## 兼容性

`v1` 发布后只新增字段，不改变已有字段的含义。客户端必须忽略不认识的字段。1.0 之前允许破坏性变更，会写入更新日志。
