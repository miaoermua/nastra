# 执行权限表（P0 权限审计）

> **性质**：只读审计产物，不含任何代码改动。
> **来源**：`docs/privileged-architecture-plan.md`（v2 草案）Phase 0 / P0。
> **日期**：2027-01-02。
> **基线**：`main` 分支工作区当前状态（含 26 个已修改 + 5 个未跟踪文件，共 31 项未提交改动；审计以工作区为准，涉及未提交代码的行在备注中标注 ⚠未提交）。
> **当前部署事实**：deb 打包的 `nastra-web.service` 与 `nastra-agent.service` 均未声明 `User=`，即以 root 运行（`packaging/deb/systemd/nastra-web.service` 注释明说「v0.1 runs as root so nastra-files can drop to target UIDs」）。因此下文所有「当前执行身份」在未降权前都是 **root**。

## 权限分级定义

- **只读观察**：读取系统状态，不改变系统（含读取敏感信息，如 journal、会话列表）。
- **普通读写**：以受限身份即可完成的读写（Nastra 自己的数据目录、普通用户文件、网络拉取）。
- **特权**：需要 root（或等价能力）才能执行：挂载/卸载、块设备写、systemd 启停、logind 电源操作、sysfs 写、跨 UID 文件操作。

---

## 一、web 直接 spawn 外部程序（进程：nastra-web，当前 root）

| # | 操作 | 当前实现位置 | 当前执行进程/身份 | 所需权限 | 目标执行位置 | 迁移备注 |
|---|---|---|---|---|---|---|
| A1 | spawn `nastra-files` helper 做复制/移动 | `crates/web/src/files.rs:273`（`run_helper`，参数不含 `--uid`） | nastra-web（root）spawn，helper 继承 root | 普通读写（同 UID 时）；跨 UID 时特权 | 普通操作：web spawn（方案 v2 认可）；跨 UID：agent 启动 | **未传 `--uid`**，helper 全程 root；helper 自身支持 `--uid` 降权（见 G1）但没人用 |
| A2 | `rsync` 同步（可带 `--delete`） | `crates/web/src/router/storage.rs:868`（`run_rsync`，`rsync_args` 构造 `-a --protect-args [--delete] [--dry-run] --`） | nastra-web（root）内同步执行 | 特权（root 身份可触碰任意目录并删除） | Worker（受限身份）；跨 UID/特权属性目标由 agent 启动 | 与 files-helper 形成两套安全模型：helper 禁 `--delete`，web 直调允许 `--delete`。方案 v2 要求删除能力分离 + 计划/确认流程 |
| A3 | `curl` 拉取每日壁纸（Bing） | `crates/web/src/wallpaper.rs:754`（`run_curl`）、`crates/web/src/wallpaper.rs:771`（`download_to`） | nastra-web（root） | 普通读写（出网 + 写 `/var/lib/nastra/wallpapers`） | 留 web（降权后以 nastra 用户运行即可） | 写自己的数据目录，无系统特权 |
| A4 | `ffmpeg` 抽取视频封面 | `crates/web/src/wallpaper.rs:794`（`generate_poster`） | nastra-web（root） | 普通读写 | 留 web（降权即可） | 处理用户上传的视频，降权后按目标用户约束 |
| A5 | `journalctl` 查询与 `-f` 跟随 | `crates/web/src/state.rs:668-715`（web 直接调 `nastra_agent::journald::query/follow`，实现在 `crates/agent/src/journald.rs:188,211`） | nastra-web（root）spawn `journalctl` | 只读观察（但 root 可读全部 unit 日志，属敏感读取） | agent（agent 已有 journald 能力与 `NASTRA_AGENT_JOURNAL` fan-out，见 F1） | 日志读取应收回 agent；agent 进程内已有 logfanout，web 侧只需订阅 |

## 二、web 经 Host seam 执行的特权操作（seam 注入点：`crates/web/src/state.rs:394-407`，实现均为 platform/agent 库、`SystemRunner` 或 zbus，身份 root）

| # | 操作 | 当前实现位置 | 当前执行进程/身份 | 所需权限 | 目标执行位置 | 迁移备注 |
|---|---|---|---|---|---|---|
| B1 | mount（util-linux `mount`） | seam：`SystemMountHost`（`crates/platform/src/mounts.rs:206` `mount_device`，命令在 :221）；路由 `crates/web/src/router/mounts.rs:434` `apply_mount`；注入 `state.rs:394` | nastra-web（root） | 特权 | agent | 方案 v2 首批 IPC 化对象之一；agent 白名单目前没有 mount/umount，需扩枚举 |
| B2 | umount | `crates/platform/src/mounts.rs:233` `umount_at`；路由 `router/mounts.rs:835`；另 `crates/web/src/power_host.rs`（PowerHost::umount）也调用 | nastra-web（root） | 特权 | agent | 与 B1 同批 |
| B3 | 格式化（`wipefs` + `mkfs.*`） | `crates/platform/src/format.rs:333`（wipefs）及 mkfs 调用（:346 附近）；路由 `crates/web/src/router/format.rs:478` `apply_format`；注入 `state.rs:396` | nastra-web（root） | 特权 | agent | 破坏性操作，方案 v2 P3 要求单独测试设备身份变化/中断等 |
| B4 | 重启（logind `Manager.Reboot`，D-Bus） | seam：`crates/web/src/power_host.rs`（`SystemPowerHost` → `nastra_agent::logind::ZbusLogindBackend`，实现 `crates/agent/src/logind.rs`，zbus 直连系统总线）；路由 `router/power.rs` `apply_reboot` | nastra-web（root，自调 zbus） | 特权 | agent（logind 模块已在 agent 库中，收回进程内即可） | 有 inhibit lock + 检查清单（plan/apply 两步），执行路径不走 shell——安全模型好，只差进程边界 |
| B5 | 关机（logind `Manager.PowerOff`） | 同 B4，`PowerAction::PowerOff`；路由 `router/power.rs` `apply_shutdown` | nastra-web（root） | 特权 | agent | 同 B4 |
| B6 | systemd unit 启停（start/stop/restart/enable/disable，任意合法 unit 名） | `SystemdHandle`（`state.rs:54-166`）直连 `ZbusSystemdBackend`（`crates/agent/src/backend.rs`）；路由 `crates/web/src/router/services.rs:83` `apply_op` | nastra-web（root，自调 zbus） | 特权 | agent（**复用现有 5 项白名单通道**，agent 已实现同样能力） | ⚠ 注意：agent 守护进程的白名单是 5 种 unit 启停，但 web 绕过 socket 直接调库，实际可操作**任意合法 unit 名**（仅 `is_valid_unit_name` 校验），白名单形同虚设 |
| B7 | SMB/NFS 共享服务的 unit 启停 | `crates/web/src/router/shares.rs`（经同一 `state.systemd` 后端起停 `smbd`/`nfs-server` 类 unit，:416 附近处理 backend 错误）；unit 候选来自 `crates/platform/src/shares.rs`（纯元数据，不执行） | nastra-web（root） | 特权 | agent | 本质是 B6 的子集，随 B6 一起走 agent |
| B8 | 写 `/sys` 调 CPU 频率/boost（cpufreq scaling_min/max_freq、no_turbo 等） | `crates/platform/src/power.rs:431` `apply_cpu_power` → `:408` `write_value`（`fs::write` 到 sysfs）；路由 `crates/web/src/router/power.rs:108` `put_cpupower` | nastra-web（root） | 特权 | agent（sysfs 写）；或评估能否只授权特定 sysfs 路径给 web 用户 | ⚠未提交：本功能整体在工作区未提交改动中（`router/power.rs`、`platform/power.rs` 均有 diff），新增 `PUT /api/v1/system/power/profile` |
| B9 | 磁盘休眠（`smartctl -s standby,now`） | `crates/platform/src/power.rs:678` `sleep_disk`；调用方一：后台 watcher `crates/web/src/disk_sleep.rs:247`；调用方二：路由 `router/power.rs:432` `sleep_disk_now` | nastra-web（root），**后台任务自动触发**，无需用户请求 | 特权（设备电源管理） | agent | 后台 watcher 意味着即使没有任何 API 请求，web 也会持续以 root 触碰设备——降权前必须先处理 |
| B10 | 生成并写入 TLS 证书/私钥 | `crates/web/src/tls.rs:124,153`（写 `/var/lib/nastra/certs`，DEFAULT_CERTS_DIR :46）；路由 `crates/web/src/router/tls.rs` | nastra-web（root） | 普通读写（私钥保密性要求目录权限收紧） | 留 web（目录 owner 改为 nastra 用户、0700） | ⚠未提交：整个 tls.rs 为新增未跟踪文件 |

## 三、web 直接读写文件系统

| # | 操作 | 当前实现位置 | 当前执行进程/身份 | 所需权限 | 目标执行位置 | 迁移备注 |
|---|---|---|---|---|---|---|
| C1 | 用户上传文件落盘（temp 暂存 → rename/copy 到 allowed-dirs） | `crates/web/src/router/files.rs`（`upload` → `place_temp_file:826`，`tokio::fs::rename`/跨设备 copy） | nastra-web（root） | 普通读写（受限目录内）；root 下实际不受 allowed-dirs 强制 | Worker（files-helper 或等价） | **与 `docs/security.md`「nastra-web 自己不读写用户文件」直接冲突**：只有复制/移动走了 helper，上传/下载是 web 亲自读写 |
| C2 | 用户文件下载（流式读取，支持 Range） | `crates/web/src/router/files.rs:610` `download` | nastra-web（root） | 普通读写（敏感读） | Worker | 同 C1 |
| C3 | 读 `/etc/nastra/nastra.toml` 配置 | `crates/web/src/config.rs:15`（DEFAULT_CONFIG_PATH） | nastra-web（root） | 只读观察 | 留 web | ⚠未提交：config.rs 有大量改动（新增 https 监听配置） |
| C4 | 写 `/var/lib/nastra/wallpapers`、`/var/lib/nastra/certs` | `wallpaper.rs:296,395`；`tls.rs:124,153` | nastra-web（root） | 普通读写 | 留 web（目录改属 nastra 用户） | 降权后需要 postinst 改目录属主 |

## 四、只读观察类（platform 探测，可留 web，降权后即可用）

| # | 操作 | 当前实现位置 | 当前执行进程/身份 | 所需权限 | 目标执行位置 | 迁移备注 |
|---|---|---|---|---|---|---|
| D1 | 能力探测：spawn 探测命令（`--version` 等）+ 超时 `kill` | `crates/platform/src/capability.rs:168`（`Command::new`）、`:204`（`kill`，仅超时清理） | nastra-web（root） | 只读观察 | 留 web（方案 v2：capability 观察 Web/Agent 都可） | kill 只作用于自己 spawn 的子进程，非特权 |
| D2 | 重启能力探测：`systemctl show`（reboot.target/poweroff.target/logind）+ `/run/reboot-required` 标记 | `crates/platform/src/power.rs:747,763` `reboot_capability`、`systemctl_show_property:741` | nastra-web（root） | 只读观察 | 留 web（探测留 web，执行去 agent，方案 v2 分层） | — |
| D3 | 登录会话枚举 `loginctl list-sessions` | `crates/platform/src/power.rs:930` | nastra-web（root） | 只读观察（敏感：会话信息） | 留 web 或 agent 均可 | 降权后普通用户可读 session 列表（logind 允许） |
| D4 | 网络接口枚举 `ip -j -d addr show` | `crates/platform/src/network.rs:225` `list_interfaces`；路由 `router/network.rs:32` | nastra-web（root） | 只读观察 | 留 web | network.rs 目前只有读路径，无修改系统操作 |
| D5 | 磁盘/文件系统/阵列/SMART 读取（lsblk、findmnt、mdadm、zpool、smartctl 查询） | `crates/platform/src/storage.rs:569,606,700,1323,1339,1348`；`crates/web/src/disk_health.rs:137`；路由 `router/storage.rs:41-45`、`router/resources.rs` | nastra-web（root） | 只读观察 | 留 web（方案 v2：storage.rs 读 Web、修改 Agent） | smartctl 查询普通用户可跑（需 udev 规则或 setuid，属打包细节） |
| D6 | `/sys/block`、`/sys/class/hwmon`、`/proc`、`/etc/os-release` 读取 | `router/resources.rs:397,440,459,494,616`；`state.rs:906,935,973` | nastra-web（root） | 只读观察 | 留 web | 普通用户可读 |
| D7 | 磁盘电源状态查询 `smartctl`（判断 standby/sleep） | `crates/platform/src/power.rs:649` `disk_power_status`；format 计划阶段也用（`format.rs:383`） | nastra-web（root） | 只读观察 | 留 web | — |

## 五、agent 库被 web 链接使用的部分（`crates/web/Cargo.toml:19` 依赖 `nastra-agent`，库代码在 web 进程内以 root 运行）

| # | 模块 | 当前实现位置 | web 侧调用点 | 性质 | 目标 | 迁移备注 |
|---|---|---|---|---|---|---|
| E1 | `backend.rs`：`ZbusSystemdBackend`（systemd D-Bus） | `crates/agent/src/backend.rs`（list_units / get_unit_status / apply） | `state.rs:15,16,65`（`SystemdHandle::connect` 直连系统总线） | list/status **只读**；apply（启停 unit）**特权** | 库实现收回 agent 进程，web 改为 socket 客户端 | 这是「web 不走 socket 自调 zbus」的核心证据；B6/B7 全部经此 |
| E2 | `logind.rs`：`ZbusLogindBackend`（logind D-Bus） | `crates/agent/src/logind.rs`（execute = `Manager.Reboot`/`PowerOff`；inhibit lock） | `web/src/power_host.rs:16,60`（`SystemPowerHost::new` 直连） | execute/inhibit **特权** | 收回 agent 进程 | B4/B5 的执行路径；agent 库已有完整实现，只差进程归属 |
| E3 | `journald.rs`：`query`/`follow`（spawn journalctl） | `crates/agent/src/journald.rs:188,211` | `state.rs:668-715` | **只读**（敏感：全系统日志） | 收回 agent（agent 已有 `NASTRA_AGENT_JOURNAL` fan-out 通路，`agent/src/main.rs:250` 附近） | 注意 `:342` 的 `Command::new("sh")` 仅在测试中，生产代码无 shell |
| E4 | `logfanout.rs`：内存日志扇出 | `crates/agent/src/logfanout.rs` | 仅 agent 进程自用（`agent/src/main.rs`），web 不链接使用 | 无身份（纯内存） | 随 E3 归 agent | 无需迁移，标注即可 |

## 六、agent 守护进程自身（进程：nastra-agent，root）

| # | 操作 | 当前实现位置 | 当前执行身份 | 所需权限 | 目标 | 迁移备注 |
|---|---|---|---|---|---|---|
| F1 | Unix socket 服务：`/run/nastra/agent.sock`，SO_PEERCRED 校验（期望 UID 来自 `NASTRA_AGENT_WEB_UID`，**默认 0**），只接受 5 种白名单 unit 启停（Start/Stop/Restart/Enable/Disable，`agent/src/main.rs:83-96`），每次操作审计日志 | `crates/agent/src/main.rs`（socket、peer 校验、dispatch） | root | 特权 | 保留为唯一特权入口，扩白名单（mount/umount/format/logind/sync 启动） | **现状：生产链路无人连接此 socket**——web 与 cli 都不连（全仓无 `agent.sock` 客户端引用），守护进程实际空转；且两服务同为 root 时 SO_PEERCRED 0 对 0 无区分度 |
| F2 | `journal-selftest` 子命令 | `agent/src/main.rs:204` 附近 | root | 只读观察 | 保留（诊断用） | — |

## 七、files-helper（nastra-files）

| # | 操作 | 当前实现位置 | 当前执行身份 | 所需权限 | 目标 | 迁移备注 |
|---|---|---|---|---|---|---|
| G1 | 文件复制/移动 helper：allowed-dirs 前缀校验 + openat2/RESOLVE_BENEATH + 内部 rsync（禁 `--delete`，`--protect-args --`）；支持 `--uid` 降权（setgid→setuid，`main.rs:258-268,298`） | `crates/files-helper/src/main.rs`（rsync 在 :220；降权在 :258） | **root**（由 web spawn，继承 root，且 web 从未传 `--uid`） | 普通读写（同 UID）；跨 UID 需特权启动方 | 保留为 Worker 基础；普通操作 web spawn、跨 UID 由 agent 启动并传目标 UID | 降权能力已实现但整条链路没用上；`docs/security.md` 说「agent 启动辅助进程」，实际是 web 启动且以 root 跑（见差异清单 #4） |

## 八、mcp 与 cli（不触碰系统的路径，列出以确认）

| # | 操作 | 当前实现位置 | 当前执行身份 | 所需权限 | 目标 | 迁移备注 |
|---|---|---|---|---|---|---|
| H1 | mcp `format_plan`/`format_apply`：经 `http://127.0.0.1:8080/api/v1/storage/format/*` 调 web API，自己不直接执行 | `crates/mcp/src/format.rs`（reqwest 调用 :63,:107 附近）；`crates/mcp/src/main.rs` | MCP 客户端 spawn 的进程（通常与用户同身份）；实际执行落在 web（root） | 无自身特权；执行权限由 web 承担 | 留「只走 Web API」（符合方案 v2） | ⚠未提交：整个 `crates/mcp/` 为新增未跟踪目录。**缺口：请求未携带任何会话/认证凭据**，而 web 的 format 端点要求会话 + CSRF + confirm token，实际可用性存疑；且 `confirmed=true` 由 MCP 客户端自传，不构成安全授权 |
| H2 | cli：`systemctl start nastra-web.service`、`pgrep`、`hostname`、curl 调 web API | `crates/cli/src/commands.rs:562,653,664`；`crates/cli/src/client.rs:124` | 调用者自己的 shell 身份（运维机器本地） | 调用者自身权限 | 保留（HTTP 客户端定位正确） | 不是服务端特权路径，列出仅为完整性 |

---

## 统计

| 分级 | 行数 | 行号 |
|---|---|---|
| 只读观察 | 10 | A5、D1–D7、E3、F2 |
| 普通读写 | 8 | A1、A3、A4、B10、C1、C2、C4、G1 |
| 特权 | 12 | A2、B1–B9、E1(apply)/E2(execute) 归入 B 组计、F1 |
| 元信息/无身份 | 4 | C3、E4、H1、H2 |

（E1/E2 的执行性质已并入 B4–B7 计数；表中按操作行计。）

## 文档承诺 vs 实际差异清单

1. **两服务都以 root 运行**：`docs/architecture.md` 组件表写 `nastra-web` 是「普通用户 nastra」、agent 是 root；实际两个 systemd unit 均无 `User=`，全部 root。web unit 注释自认「v0.1 runs as root」。（`packaging/deb/systemd/*.service`）
2. **web 不走 agent 的 Unix socket**：`docs/architecture.md` 总览图和 `docs/security.md`「agent 是最后一道防线」都假设 web→socket→agent；实际 web 链接 `nastra-agent` 库、在 web 进程内直连 D-Bus（`state.rs:65` systemd、`power_host.rs:60` logind），agent 守护进程的 socket 在生产中无人连接。特权边界没有真正切过去。
3. **agent 白名单被绕过**：`docs/security.md` 承诺「只接受枚举中定义的操作」「没有执行任意命令的接口」；该白名单（5 种 unit 启停）只在 agent 守护进程内生效，而 web 经库直调 `ZbusSystemdBackend::apply`，可启停**任意合法 unit 名**（含 `nastra-agent.service` 自身），白名单对实际流量无约束力。
4. **files-helper 启动方不符**：`docs/security.md` 写「agent 启动一个以目标 UID 运行的辅助进程 nastra-files」；实际是 web 直接 spawn（`files.rs:273`），且不传 `--uid`，helper 以 root 运行。降权代码（`files-helper/src/main.rs:258`）存在但从未被调用。
5. **web 直接读写用户文件**：`docs/security.md` 写「nastra-web 自己不读写用户文件」；实际上传落盘（`router/files.rs` `place_temp_file`）与下载流式读取（`router/files.rs:610`）都是 web 进程亲自读写 allowed-dirs 内的用户文件，只有复制/移动走了 helper。
6. **前端并非嵌入二进制**：`docs/architecture.md` 技术选型写 SPA「构建后嵌入二进制」；实际从 `/usr/share/nastra/web` 磁盘目录服务（`crates/web/src/lib.rs:180`），全仓无 rust-embed 依赖。
7. **两套文件传输安全模型并存**：helper 的 rsync 禁 `--delete`，web 路由的 `run_rsync`（`router/storage.rs:868`）允许 `--delete`，且不经任何 helper 约束、无计划/确认流程绑定到 Worker。
8. **日志读取在 web 侧**：架构图把 journald 归 agent；实际 web 直接 spawn `journalctl`（query 与 `-f` follow），agent 的日志 fan-out 通路（`NASTRA_AGENT_JOURNAL`）在生产默认不开。
9. **mcp 无认证凭据**：mcp 走 web API 的路线正确，但不携带会话/CSRF 凭据，`confirmed=true` 客户端自传即过——与 `docs/security.md`「不信任 web 的任何输入」的对称要求（web 应独立验证授权）尚未对齐。
10. **SO_PEERCRED 无区分度**：agent 默认期望 web UID 为 0（`agent/src/main.rs` `DEFAULT_WEB_UID`），两服务同 root 时 peer 校验恒通过，等于没有校验。

## 迁移优先级建议

**最高优先级（最先接 IPC，对应方案 P1）**

1. **B1–B5：MountHost / PowerHost / FormatHost 接真实 agent IPC**。这是最大的特权面（挂载、卸载、格式化、重启、关机），且 agent 库中 logind 实现已完备、mounts/format 的执行逻辑已收敛在 seam 后——把 seam 的生产实现从「本地直调」换成「socket 客户端」改动面最小。agent 侧扩枚举（mount/umount/format/reboot/shutdown + 参数再校验）。这一步做完，web 降权（P2）才有意义。
2. **B6/B7：systemd 启停收回 agent socket**。agent 守护进程的 5 项白名单通道**已经存在且已实现**，只是没人用——web 把 `SystemdHandle` 换成 socket 客户端即可立即兑现 `docs/security.md` 的白名单承诺，同时消灭「任意 unit 启停绕过白名单」的差异 #3。成本最低、兑现最快。
3. **B9：磁盘休眠后台 watcher 迁离 web**。它是唯一**无用户请求也会自动以 root 触碰设备**的路径，web 降权前必须先摘掉或改经 agent；不处理它，降权当天就会出错。

**次优先（P2–P4）**

- C1/C2/A2/G1 文件链路统一：上传/下载与 rsync 收进 helper/Worker 模型，`--delete` 独立成删除策略；跨 UID 由 agent 启动 helper 并传 `--uid`（能力已有）。
- B8（cpufreq sysfs 写）随 P1/P2 一起接 agent；⚠ 该功能尚未提交，正好在提交前决定归属，避免二次搬运。

**可以留 web（降权后即可）**

- 全部只读观察（D1–D7、A5 的查询部分可留 web 直读 journal，或随日志模块一起收 agent——建议后者以兑现差异 #8）。
- A3/A4（壁纸 curl/ffmpeg）、B10/C4（自己的数据目录写入）：降权后以 nastra 用户运行即满足，无需 IPC。
- H2（cli）保持纯 HTTP 客户端；H1（mcp）保持只走 web API，但补上认证凭据方案。

## 审计方法备注

- 全仓 grep `Command::new`、`zbus`、`/dev/`、`/sys/`、`/etc/`、fs 写入调用逐一核实；Host seam 以 `crates/web/src/state.rs` 的注入点为锚（`mounts`/`formats`/`power`/`probe`/`systemd` 五个可替换句柄，:185-231 与 :394-407）。
- 测试代码中的 `Command::new`（如 `agent/src/journald.rs:342` 的 `sh -c`、`auth.rs` 的临时文件操作）不计入执行表。
- 工作区未提交改动共 31 项（26 修改 + 5 未跟踪），本审计未改动其中任何文件。

---

## P2 迁移状态（2027-01-02 更新）

P2（web 降权 + Worker 权限 + deb 联合发布）实施完成后，各条目的当前状态：

| 条目 | P2 状态 | 说明 |
|---|---|---|
| A1 | ✅ 普通操作留 web spawn（继承 nastra 用户）；跨 UID 由 agent 受控启动 | `crates/web/src/files.rs` 仍直接 spawn `nastra-files`，但降权后以 nastra 用户运行；agent 新增 `RunFileWorker` op，从受控配置解析目标 UID，web 不能传任意 `--uid` |
| A2 | ⏳ 未迁移 | `run_rsync` 仍由 web 直接执行；降权后以 nastra 用户运行（非特权身份），但 `--delete` 与 helper 的双安全模型差异保留，待 P3 统一 |
| A3/A4 | ✅ 留 web（降权后以 nastra 用户运行） | 写自己的数据目录，无系统特权 |
| A5 | ⏳ 未迁移（journalctl 留 web） | 降权后 journalctl 以 nastra 用户运行；读 journal 的敏感性问题随日志模块 P3+ 处理 |
| B1 | ✅ 已迁 agent | `AgentMountHost` → socket `Mount`；agent 侧统一设备/mountpoint 校验 + mountinfo 复核 |
| B2 | ✅ 已迁 agent | `Unmount` 带设备绑定（plan 设备不符即拒）、子挂载检测、默认普通卸载不 lazy/force |
| B3 | ✅ 已迁 agent | `Format` 带设备指纹复核（plan 侧捕获、apply 侧独立重读）、holders/swap 检查、format 串行化互斥、fstype 枚举白名单 |
| B4/B5 | ✅ 已迁 agent（P1 完成） | logind 经 agent D-Bus |
| B6/B7 | ✅ 已迁 agent（P1 完成） | unit 启停走 socket 5 项白名单；web 的 `SystemdHandle` 在 agent 不可达时失败关闭（只读枚举为空列表，特权操作报不可用），无本地回退 |
| B8 | ✅ 已迁 agent | `ApplyCpuPower` op；`crates/web/src/router/power.rs` `put_cpupower`/`put_power_profile` 经 `AgentControl` trait 走 socket，web 不再写 sysfs |
| B9 | ✅ 已迁 agent | watcher 移入 `crates/agent/src/disk_sleep.rs`（agent 启动从 `/var/lib/nastra/disk-sleep.json` 恢复策略）；web 删除后台 watcher 启动路径（`main.rs`），`PUT /api/v1/storage/sleep` 经 `SetDiskSleep` 下发，`POST /api/v1/storage/disks/{name}/sleep` 经 `SleepDisk`；web 仍是配置业务所有者（DB settings） |
| B10 | ✅ 留 web（目录 owner 改 nastra 用户，postinst 处理） | `/var/lib/nastra` nastra:nastra 0750 |
| C1/C2 | ⏳ 未迁移 | 上传/下载仍由 web 亲自读写 allowed-dirs；降权后以 nastra 用户运行（非 root），与 `docs/security.md` 的 Worker 模型差异保留，待 P3 |
| C3/C4 | ✅ 留 web（降权后即可） | — |
| D1–D7 | ✅ 留 web（只读观察，降权后普通用户可读） | — |
| E1–E4 | ✅ 已收回 agent（P1 完成） | web 不再链接 `nastra-agent` 库（`crates/web/Cargo.toml` 无该依赖）；web 只经 socket 客户端 |
| F1 | ✅ 扩白名单 | `AgentRequest` 现含：只读枚举/探测（ListUnits/GetUnit/Capabilities）、5 项 unit 启停、Mount/Unmount/Format、Reboot/Shutdown、ApplyCpuPower/SetDiskSleep/SleepDisk、RunFileWorker；协议 major=2 强制握手（major 不一致拒绝执行并关闭连接）；审计日志含 op/UID/稳定目标/结果/失败阶段 |
| G1 | ✅ 降权链路兑现 | `nastra-files` 普通操作 web spawn（nastra 用户身份）；跨 UID 由 agent spawn（`crates/agent/src/workers.rs` + `spawn.rs`：setgroups→setgid（用户库解析）→setuid→清 capabilities→no_new_privs→资源限制，降权在数据访问前）；helper 自身 `drop_to_uid` 同步补全同一序列，UID<1000 一律拒绝 |
| H1/H2 | 不变 | 仍只走 HTTP |

### P2 遗留（明确不在本次范围）

1. **A2 rsync 双安全模型**：`run_rsync` 的 `--delete` 路径仍在 web 进程内（降权后非特权，但模型不统一），P3 与 C1/C2 一起收进 Worker。
2. **A5/C1/C2 journal 与用户文件读写**：降权后以 nastra 用户运行即无 root 风险，但与 `docs/security.md`「web 不读写用户文件」的差异需 P3 兑现。
3. **H1 mcp 认证凭据**：仍未携带会话凭据，P3+ 处理。
4. **systemd 实测**：已做（见下）。

### P2 真机验证（2027-01-02，Debian 13 / systemd 257 容器，10.0.0.25，0.2.35）

- `nastra-web` 以 `nastra`（sysusers 分配 UID 987）运行、`nastra-agent` 以 root 运行；`agent.env` 写入 `NASTRA_AGENT_WEB_UID=987`。
- `/run/nastra` root:nastra-agent 0750、`agent.sock` 0660；`nastra` 用户经 socket `ListUnits` 成功（224 个 unit），`nobody` 被拒（Permission denied）。
- 经 socket 以 nastra 身份 `StartUnit` 一个临时 unit 成功，agent 审计日志 `caller_uid=987`。
- web unit：User/Group=nastra、SupplementaryGroups=nastra-agent、NoNewPrivileges、ProtectSystem=strict、ProtectHome、PrivateTmp、ReadWritePaths=/var/lib/nastra、AmbientCapabilities=CAP_NET_BIND_SERVICE（可选 80/443 跳转能绑）；API 8088 返回 200。
- 真机暴露并已修的 P2 缺陷（commit `adb7567` `2268cb2` `dc78f98` `b067239` `ec55179` `9794fa4`）：
  - sysusers.conf 的 `g` 行带了 GECOS 字段导致 systemd-sysusers 报错、账号没建出来（web 217/USER）；
  - `RuntimeDirectory` 是 root:root 0750，nastra 用户进不了目录（agent 启动时把目录也 chgrp 到 nastra-agent 0750）；
  - `ListUnits` D-Bus 回复按 9 列解析，systemd 257 实际是 10 列 `a(ssssssouso)`（改为按 signature 派发）；
  - web 启动时探测 agent 一次失败就永久 `Unavailable`（改掉锁存，按需连接、agent 回来即恢复）；
  - 降权后可选 80/443 TLS 跳转绑不了 80/443 → 加 `AmbientCapabilities=CAP_NET_BIND_SERVICE`；
  - `packaging/build-deb.sh` 装 sysusers.conf 前没建 `usr/lib/sysusers.d` 目录。
- 老 deb（0.2.20）打出来的 `/usr/share/nastra/web` 归属 501:staff 的旧文件是旧构建残留，新构建通过 `tar --uid 0 --gid 0` 正确为 root:root。
