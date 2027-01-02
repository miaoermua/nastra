# 计划

所有尚未落地的计划集中在这里。已经实现的能力见 [功能](features.md)；接口契约、设计规范、安全模型等仍看各自的文档。

## 1. 存储空间（StorageSpace）

对标飞牛的单层「存储空间」：用户面对的对象是一个「空间」，阵列（mdadm）、文件系统和挂载点是它的内部实现，不单独暴露「存储池」层。代码对象命名 `StorageSpace`，界面文案用「存储空间」。

### 1.1 磁盘角色

磁盘列表改为只读资产表，只展示和标记角色，不再给每块盘无条件挂「格式化」按钮：

| 角色 | 判定 | 允许的操作 |
|---|---|---|
| 系统盘 | 挂载 `/` / `/boot/efi`，或其分区承载根文件系统（含 LVM / md 祖先） | 只读展示 |
| 空间成员 | 已属于某个存储空间的阵列 / LVM 的成员盘 | 显示所属空间，不能单独操作 |
| 未使用 | 无文件系统、未挂载、无 holder、无阵列成员关系 | 创建存储空间、导入已有文件系统 |
| 外接 | `transport=usb` 或 sysfs `removable=1`（U 盘、移动硬盘、读卡器） | 挂载、卸载、弹出；默认不参与创建空间 / RAID |

「格式化」保留为底层原语（`POST /api/v1/storage/format/*`），但降级为空间详情里的维护动作，不作为新盘的入口。

### 1.2 对象模型

```
SpaceOrigin = created | imported | external
StorageSpace {
  id, name, origin, state(healthy|degraded|failed|mounting|unknown),
  filesystem, device, mountpoint, size_bytes, used_bytes,
  raid: { level, members[], failed_devices, active_devices, rebuild } | null,
  created_at
}
```

- **created**：Nastra 用空闲固定盘创建的空间；删除空间是销毁（卸载 → 删文件系统 / 阵列 → 清签名）。
- **imported**：接管已有文件系统 / 阵列上的文件系统；**导入永远不 wipe、不格式化**；移除时只是卸载并取消托管。
- **external**：外接盘上的文件系统；单独一栏展示，允许挂载 / 弹出，不参与 RAID。

### 1.3 创建流程（plan → apply）

1. 选盘：只列出「未使用」固定盘，排除系统盘、外接盘、已挂载 / 有 holder / 已在阵列或空间中的设备。
2. 选 RAID 类型：单盘（无阵列）、RAID 0 / 1 / 5 / 6 / 10；显示实际可用容量与最小盘数校验。
3. 选文件系统：`btrfs` / `ext4`（`vfat` 不用于存储空间）。
4. 选挂载点：默认 `/vol<N>`（对齐飞牛习惯，可改单层路径；校验规则独立于临时挂载的 `/mnt/<name>`）。
5. plan 列出步骤与影响：清旧签名（`wipefs -a`）→ `mdadm --create`（按需）→ `mkfs.<fs>` → 写持久挂载 → 挂载校验；记录每块盘的身份指纹（路径 + major/minor + 容量 + 型号 + 序列号）。
6. apply 由 agent（root）执行，执行前重新读取并比对设备身份与指纹，状态变化返回 `PLAN_STALE`；任何一步失败按逆序补偿（卸载、停用阵列）。
7. 结果写入 Job 与审计日志；成功后刷新空间 / 磁盘 / 文件系统视图。

第一版不做 LVM：`md → mkfs → mount` 足够；等需要「一个阵列切多个空间 / 在线扩容」再加 LVM 层，届时再把阵列层对应到「存储池」概念。

### 1.4 持久挂载

- 创建 / 导入的存储空间必须开机自动挂载：由 agent 写入 systemd `.mount` 单元（或带 `nofail` 的 fstab 条目），挂载后以 `findmnt` 校验设备与挂载点一致。
- 现有 `/api/v1/storage/mount` 的「临时挂载、不写 fstab」语义保留，不用于存储空间。
- 移除空间 / 导入项时同步删除持久挂载配置；卸载失败要保留原状并报告原因，不做部分破坏。

### 1.5 导入已有文件系统

设置 → 存储 → 存储空间提供「导入已有文件系统」，候选来自 `lsblk` 中已识别出文件系统且未被空间占用的设备：

- 普通分区（`/dev/sdd1`，ext4 / btrfs / xfs / vfat）
- LVM 逻辑卷（`/dev/mapper/...`，要求已激活）
- md 阵列上的文件系统（先由 agent 以 root 运行 `mdadm --detail --scan` 补全阵列关系）
- 飞牛这类 md → LVM → btrfs 布局：按文件系统这一层识别并接管（如 `/vol1` 的 btrfs LV），详情里再展示上层的 LV / md 关系。

界面显示设备、文件系统类型、UUID、标签、容量、是否已挂载、所属阵列 / LVM；用户选择挂载点后确认。未挂载的生成持久挂载；已经挂载的（例如系统里现成的 `/vol1`）允许直接「纳入管理」，只登记元数据与现有挂载点，不改挂载状态。

### 1.6 USB / 外接设备

- 单独区域或单独的「外接设备」列表，不混进存储空间。
- 默认不自动纳入空间、不参与 RAID 创建；选盘列表直接过滤。
- 支持挂载到临时挂载点、卸载 / 弹出（提示可安全拔出）、查看容量与文件系统。
- 文件系统支持取决于内核模块（如 ntfs3 / exfat），缺模块时如实显示不支持。
- 外接盘格式化放到详情里的二级维护操作，不作为主按钮。

### 1.7 存储健康与异常监控

沿用现有通知渠道（通知中心 + SSE + 所有 admin 账号），补上缺口：

- **SMART 探针迁到 agent**：当前 `disk_health` 在 `nastra-web`（`nastra` 用户）里跑 `smartctl`，在非 root 安装上得到 `Permission denied`，每块盘都会误报 `smart_read_failed`。探针应走 agent（root），web 只消费结果和发通知；清理旧的误报签名。
- **阵列读取迁到 agent**：`mdadm --detail --scan` / `--detail` 需要 root；当前 web 直接执行，飞牛上返回空数组。改走 agent 后解析 `state`（`clean` / `clean, degraded` / `FAILED`）、`Active Devices`、`Failed Devices`、`Rebuild Status`，给出结构化健康值（healthy / degraded / rebuilding / failed）。
- **阵列监控**：复用 SMART 监控骨架（签名变化才通知、恢复发 info），降级 / 失败 / 重建完成都要通知，链接到对应空间详情。
- **空间级健康聚合**：空间状态 = 成员盘 SMART + 阵列状态 + 文件系统挂载状态 / 容量；UI 用徽章高亮，不再把 mdadm 原始英文串直接展示。
- 这一轮只做发现与提醒，不做自动重建、换盘、scrub 自愈。

### 1.8 API 草案

| 方法 | 路径 | 说明 |
|---|---|---|
| GET | `/api/v1/storage/spaces` | 存储空间列表（含状态、RAID 概览、挂载点、容量） |
| POST | `/api/v1/storage/spaces/plan` / `apply` | 用空闲盘创建空间 |
| POST | `/api/v1/storage/spaces/import/plan` / `apply` | 导入已有文件系统 |
| POST | `/api/v1/storage/spaces/{id}/remove/plan` / `apply` | 销毁（created）或取消托管（imported） |
| GET | `/api/v1/storage/removable` | 外接设备列表 |
| POST | `/api/v1/storage/removable/{device}/mount` / `unmount` | 外接设备挂载 / 弹出 |

所有写操作继续走 plan → apply + 指纹复核 + Job + 审计，权限归 `storage.disks.manage`；协议新增的 agent 操作同样做独立校验。

### 1.9 分批与验收

| 阶段 | 内容 |
|---|---|
| S0 | agent 侧只读探测：mdadm 枚举 / 详情、SMART 探针迁 agent、磁盘 / 文件系统读取；清误报；修阵列接口权限。阵列结构化解析 + 降级 / SMART 告警。 |
| S1 | 存储空间对象 + 创建（RAID 0/1/5/6/10 + ext4/btrfs + 持久挂载）plan/apply + 设置页 UI；磁盘表改只读；撤掉每盘格式化按钮。 |
| S2 | 导入已有文件系统（分区 / LVM / md 上文件系统、已挂载纳管）；外接设备区域与挂载 / 弹出。 |
| S3 | 空间级健康聚合、维护动作（格式化 / 删除）、通知链接到空间详情；之后再做 LVM / 多卷 / 扩容 / 快照。 |

S0 验收：飞牛上 `storage/arrays` 能看到 md0（raid0，clean，成员 sdb1/sdc1）；SMART 读取不再 Permission denied，也不再产生误报；阵列降级和 SMART 异常都能触发一次通知并在恢复后发 info。

S1 验收：用 `sdd` 创建单盘 ext4 空间成功并自动挂载，重启后仍在；用两块空盘创建 RAID 1 / RAID 0 成功；系统盘 / 已挂载盘 / 外接盘不出现在选盘列表；plan 过期或设备变化返回 `PLAN_STALE`；删除 created 空间后盘恢复为未使用。

S2 验收：已有 ext4 / btrfs 文件系统导入后不被格式化、数据可读、重启自动挂载；飞牛 `/vol1` 能识别并纳管；USB 盘出现在外接设备区域且不进入 RAID 选盘。

## 2. 软件包管理与系统更新

包管理器接入做成 Nastra 的共享基础设施 **Package Management（软件包管理子系统）**，系统更新只是第一个消费者，同时支撑 NAS 初始化、软件商店和 Nastra 自身更新。

分层：

- **core**：领域模型、通用接口、事务约束（不知道「初始化需要 mdadm」这类业务）
- **platform**：发行版适配（apt / dnf / pacman 探测、命令翻译、输出解析、原生语义）
- **agent**：全部特权执行——全局事务锁、transient unit、日志采集、任务恢复；四个消费方共用一把锁
- **web**：只经 agent 发起任务，不直接碰包管理器
- **消费方**：决定为什么装、允许装什么、怎么向用户解释风险

### 2.1 底座最小能力（第一版）

- 能力发现：探测可执行文件 / 数据库 / 运行能力，区分 Detected / Available / Healthy / Supported，不按发行版名推断
- 包查询：已安装包、可升级包、候选版本（`PackageId = manager + name + arch`）
- 事务规划：消费方只提交目标状态，底座调原生解析器算完整事务
- 事务执行：结构化请求（绝不暴露 `execute(command)`），经 agent + transient unit
- 事务状态：锁、进度、日志、失败结果、包管理器健康（未完成配置 / 依赖破损只检测报告）

第一版明确不做：通用回滚、软件源编辑、AUR 自动构建、自动依赖修复、缓存清理、版本锁定、自动降级、安装包管理器本身。

### 2.2 关键约束

1. **Desired-state 驱动**：消费方提交「要装 mdadm」，底座查现状、算差异、调原生依赖解析。
2. **保留发行版原生语义**：统一的是操作意图和结果模型，不支持的能力如实报 unsupported。
3. **全局事务互斥在 agent 层**：单事务互斥 + Busy 返回，不做排队。
4. **危险操作复用统一框架**：系统更新 / 初始化 / 商店 / 自更新都是 Operation Framework 上的 PackageTransaction，不另建审批机制。
5. **agent 升级中被重启后能恢复任务状态**：任务持久化 + 启动扫描 + journal 游标。

### 2.3 商店与初始化

- 商店：**精选目录 + 原生包管理器执行**，不自建分发；目录存逻辑软件 ID + 各生态安装映射（apt / dnf / pacman → 包名），执行前验证映射在当前系统真实可用。AUR 单独做来源适配，不当普通 pacman 包自动装。模块分发两条路并存：native package（deb/rpm）或 Nastra module artifact（仓库 / 签名 / api_version 校验）。商店 = 统一入口 + 多 Provider（Native Package / Nastra Module / 外部已验证安装器）。
- NAS 初始化：依赖分四类——核心运行依赖归 deb Depends；功能依赖归 Setup（按启用的功能算，不开 RAID 就不装 mdadm）；可选集成依赖归模块；外部服务归用户。算危险操作，同批需求合并成一个 plan 一次确认；删除 / 升级关键组件必须显著标出。无可用包管理器时如实标记不支持，不自动下载安装包管理器。
- Self Update：Nastra 自身升级是消费者，但备份 / 迁移 / 服务恢复 / 配置保护属于 Nastra 生命周期管理，不塞进 Package Management。

### 2.4 阶段计划

| 阶段 | 内容 | 工作量 | 前置 |
|---|---|---|---|
| Phase 0a | 升级生命周期修复：postinst configure 按 policy-rc.d 语义恢复服务（优先 dh_installsystemd），覆盖首次安装 / 升级 / reconfigure / 失败恢复；手动 apt upgrade 也能恢复；迁移前备份落盘验证 | 1～2 天 | 无 |
| Phase 0b | Package Management 底座：core 模型 + 接口、platform apt 探测适配、agent 事务锁 + transient unit + 任务持久化、事务模拟与结果记录、异常状态检测 | 5～8 天 | 现有 agent 权限边界、任务存储、危险操作接口 |
| Phase 1 | 系统更新接入（第一个完整消费者）：检查 / 版本差异 / 数量空间摘要、plan 指纹 + 10～15 分钟有效期、Revalidate 不一致即 Plan Stale、限 `apt-get upgrade`、实时日志（journald → agent → SSE/WS）、reboot-required 只提示、失败 / 部分失败 / NeedsRepair 上报 | 3～5 天 | Phase 0b |
| Phase 2 | NAS Setup 依赖管理：功能 → 依赖映射、批量安装 plan、缺失与异常处理 | 3～5 天 | Phase 0b，最好等 Phase 1 事务稳定 |
| Phase 3 | 多发行版后端：dnf 第二批、pacman 第三批，接口不变 | 5～10 天起 | Phase 0b 接口稳定 |
| Phase 4 | 软件商店：精选目录、安装映射验证、装卸 / 更新操作 | 7～12 天起 | 至少一个稳定后端 |
| Phase 5 | 模块分发（仓库 / 签名 / 升级 / 恢复）+ 定时检查、通知、维护窗口；自动执行默认关 | 单独估算 | 商店 + 模块生命周期设计 |

### 2.5 验收清单

Phase 0b：

- 查询已安装包 / 可升级包 / 候选版本
- 安装、升级、卸载请求模型 + 原生事务模拟
- 全局事务互斥与 Busy 返回
- 包管理器异常状态检测（只报不修）
- 同一接口可被系统更新与 Setup 两个消费方使用

Phase 1：

- 识别 apt，列出可升级包与版本差异、数量 / 空间 / 风险摘要
- 检查 apt / dpkg 占用状态（只提示，不停 unattended-upgrades）
- 完整 Plan → Review → Confirm → Revalidate → Execute，指纹版本级，变化必须重新审批
- 单事务互斥；不擅自 autoremove / full-upgrade
- transient service 执行，页面断开继续，实时 + 历史日志
- 失败 / 部分失败 / dpkg 异常可报告；agent 重启后恢复任务
- reboot-required 可检测可展示，不自动重启
- Nastra 自身升级：自动备份、迁移可验证、`/etc/nastra` 与 `/var/lib/nastra` 不被覆盖、手动 apt 升级也能恢复服务

## 3. 备份与恢复（剩余部分）

Phase 1、Phase 2 已落地（见 [功能](features.md)）：`.tar.zst` 归档（数据库快照 + `/etc/nastra` + 证书目录 + `manifest.json`）、备份验证、`admin backup/export`、`admin restore plan/apply`（兼容旧版纯 `.db`）、恢复前自动归档、原子替换回滚与配置回滚、保留策略、自动备份调度器（可配置开关与本地时间）、`GET|PUT /api/v1/system/backup-settings`、`GET|POST /api/v1/system/backups`、`GET /api/v1/system/backups/{name}/download`、`DELETE /api/v1/system/backups/{name}`，以及「设置 → 系统」的备份管理界面。剩余：

| 阶段 | 内容 | 优先级 |
|---|---|---|
| Phase 3 | 面板发起恢复（Agent 独立执行）、跨版本恢复、SQL dump、远程备份目标、加密备份 | P2/P3 |

设计原则保持不变：

1. 备份和恢复不对称：备份是非破坏快照，恢复是覆盖数据的维护操作，不强行共用执行框架。
2. CLI 是最终救援入口：Web / Agent / 界面全坏时用户仍能 SSH 恢复。
3. 备份文件是可移植资产：标准 `tar.zst`（zstd 压缩的 tar）+ 标准 SQLite 文件，不做 Nastra 私有格式；`manifest.json` 只记录版本、哈希与条目，不含额外机密。
4. 恢复前必须自动备份当前库与配置（`pre-restore-*`，完整归档），恢复只允许当前版本支持的 schema；解包拒绝任何绝对路径与 `..`。

## 4. 安全边界收紧（剩余部分）

P0（特权操作审计）、P1（Agent IPC）、P2（web 降权、files-helper 降权、B8/B9 迁 agent、protocol 握手、sandbox）已落地，见 [功能](features.md)。剩余：

- **P4 Storage Sync 独立化**：移除 web 直接 `rsync`（当前 `router/storage.rs` 的 `run_rsync` 仍允许 `--delete`），同步统一走受限 Worker / Agent；删除策略与普通复制分离（`SyncDeletionPolicy::{Never, DeleteExtraneous}`）；计划先做 dry-run 摘要再确认；目标目录边界、防符号链接逃逸、删除数量异常拒绝、支持取消与部分完成/完整失败区分。
- **P5 加固**：审计完整性（web 侧审计事件与 agent 审计打通）、Agent 崩溃恢复、Worker 安全测试补充、`security.md` 与 `architecture.md` 随实现同步。
- 后续特权操作（系统更新、快照等）随对应模块加入枚举，包括需要 systemd 长任务的操作。

## 5. 通知、连接状态与电源反馈

现状只有两处局部提示：日志页 SSE 的「已连接 / 未连接」徽章、电源页的 `reboot-required` 徽章；另外 SMART 告警在非 root 下还是误报。断线、关机 / 重启过程、网络异常都没有全局反馈。主流 NAS（群晖 DSM 的通知规则、QNAP Notification Center、TrueNAS Alerts 等）都把「连接中断 / 恢复、电源事件、存储与网络异常」做成事件告警；至少连接状态和电源过程要在界面上有明确反馈。

### 5.1 连接状态与断线反馈

- **浏览器 ↔ Web**：基于 SSE / 健康端点维护全局连接状态。断开后显示顶部横幅「与服务器的连接已断开，正在重连…」（带最后在线时间与重试状态），恢复后自动消失并提示已恢复；不要在断线时只留下满屏「加载失败」。
- **通知 SSE**：`NotificationBell` 目前只在 `onOpen` 刷新，`onError` 静默；补上断开 / 重连状态，重连后重新拉取通知列表（补齐断线期间漏掉的事件），必要时给未读增量提示。
- **Web ↔ Agent**：增加健康检查（周期性走 agent socket 的只读 ping / 状态查询）并暴露到系统状态；agent 不可达时全局横幅提示「系统代理未连接，特权操作暂不可用」，恢复后提示；给管理员发一条 info 恢复通知可选。
- **长任务**：断线期间 Job 继续在服务端执行；重连后客户端按 `job_id` 恢复进度，不因刷新 / 断线丢失状态。
- 前端请求级错误仍保留面板级 `Unavailable` 与 toast；增加全局离线时不再重复弹大量 toast。

### 5.2 关机 / 重启反馈

- **执行前**：保留现有计划检查清单（活动同步任务硬阻止、临时挂载、共享客户端、排队任务、登录会话）；确认页明确写出「将断开当前所有在线会话与共享连接」；可选向所有管理员写一条 info 通知记录（谁、何时、执行什么）。
- **执行中**：apply 在调用 logind 前先把主机生命周期状态持久化（`power_state: shutting_down | rebooting`、发起人、时间、plan/job id）；浏览器端检测到关机 / 重启状态或连接断开时，显示明确的过渡页 / 遮罩「设备正在重启（或关机），完成后会自动重新连接」，持续重试健康检查，而不是报普通网络错误；关机场景提示「设备已关机，可关闭此页面，开机后访问原地址」。
- **恢复后**：连接恢复后显示「重启完成」并刷新会话；记录电源事件（谁在何时发起了重启 / 关机，结果成功 / 失败）。
- **非正常关机检测**：用持久化标记 / boot id 区分正常关机与断电 / 崩溃；下次启动时给所有管理员发 warning 通知「系统上次为异常关机，已恢复运行」并写入事件日志（参考 DSM 的「系统关机异常」通知项）。
- 后续再做定时关机 / 重启的计划与提前提醒（如关机前 N 分钟通知在线会话）。

### 5.3 事件与通知的数据模型

把「发生了什么」（事件/告警）和「推给谁、读了没」（通知）拆开，避免每个模块各自调 `notify()` 写死一条消息：

- **`alert_events` 事件表**（命名避开现有全局 SSE `/api/v1/events`）：每条持续性问题一行——`id`、`kind`（如 `storage.smart` / `storage.array` / `power.abnormal_shutdown` / `network.link_down`）、`category`、`level`、`signature`（稳定指纹，用于去重）、`state`（`active` / `resolved`）、`title` / `body` / `payload`、`link`、`source`（哪个探针/操作上报）、`first_seen_at`、`last_seen_at`、`resolved_at`。
  - 状态机：`detected → active`（首次出现，写一条事件并投递）→ 指纹变化时更新标题/正文并按级别决定是否再次投递 → `resolved`（标记解决并投递恢复 info）。一次性操作（服务启停、电源操作结果）也写事件，直接以成功/失败落库留历史。
  - 事件唯一性按 `(kind, signature)` 约束，恢复时按同一行关闭，不做「每次检查插入一行」。
- **`notifications` 通知表**（保留现有结构）：仍是「发给某个用户的一条消息」（id、username、title、body、level、link、created_at、read），新增 `event_id` 关联到事件。事件首次出现 / 变化 / 恢复时按收件人（管理员、操作者、在线会话）fan-out 每人一条；已读状态仍按用户维度。
- **`notification_rules` 规则表**（第一版可用代码内置默认，表结构预留）：`category`、最小级别、是否站内投递、收件人组（all_admins / operator / session）、外部渠道开关（后续接邮件 / Webhook）。
- **职责边界**：探针与监控器只上报事件（`report_event(kind, signature, state, …)`），不直接写通知；规则层决定投递对象与级别；通知模块统一写通知表并走 SSE + 浏览器 Notification。`disk_health` 的 `storage.smart_alert_state` 签名状态迁移进 `alert_events`，`services` 的成功/失败通知也改走同一入口。
- **保留**：已解决事件保留一段时间或按条数清理；通知沿用现有「清空 / 已读」交互。事件表与审计日志分离——事件是系统状态，审计是谁做了什么。

### 5.4 事件类别与通知规则

参照群晖「通知规则」按事件类别分发（站内通知中心 + SSE + 浏览器 Notification 已有，外部渠道后加）：

| 类别 | 事件示例 | 级别 |
|---|---|---|
| 存储 | SMART 异常 / 恢复、阵列降级 / 重建 / 失败、存储空间故障、容量阈值 | error / warning / info |
| 电源 | 计划重启 / 关机结果、异常关机、UPS 事件（如有） | info / warning / error |
| 网络 | 接口 link down / up、默认路由 / 网关不可达、证书即将到期（如剩余 14 天） | warning / error |
| 系统 | 服务进入 failed、后台任务失败 | warning / error |
| 安全（后续） | 多次登录失败、IP 封锁 | warning |

- 每条事件带稳定签名去重，只在出现或变化时通知，恢复时发 info；通知带 `link` 跳到对应页面。
- 通知中心保留等级（info / warning / error）与未读状态；浏览器 Notification 已在权限允许时触发。
- 外部推送（邮件 / Webhook / Telegram 等）作为后续阶段，按类别配置规则与渠道；先保证站内闭环。
- 网络类监控归 agent 侧只读探测（接口 carrier / operstate、默认路由），不在 web 里直接依赖外部命令。

### 5.5 分批与验收

| 阶段 | 内容 |
|---|---|
| N0 | 前端全局连接状态：SSE 断线 / 重连横幅、通知 SSE 断线处理与重拉、agent 健康端点与降级横幅、断线时不堆叠报错 |
| N1 | 电源生命周期反馈：持久化 power_state、重启 / 关机过渡页与自动重连、电源事件记录、异常关机检测 + 管理员通知 |
| N2 | 事件模型与监控补齐：`alert_events` + `notifications.event_id` 拆分、`report_event` 上报入口、通知规则模型；阵列 / SMART 告警接上存储计划 S0、网络接口 / 路由 / 证书检查、服务 failed 监控、事件签名与恢复通知 |
| N3 | 外部通知渠道（邮件 / Webhook 等）与定时电源任务提醒 |

验收：

- 浏览器断网或停掉 `nastra-web`：几秒内出现「正在重连」横幅；恢复后自动消失，通知列表补齐断线期间新增项。
- 停掉 `nastra-agent`：出现「系统代理未连接」降级提示；agent 恢复后自动恢复，不锁死为永久不可用。
- 点击重启：页面进入「正在重启」状态并持续重试；主机回来后自动恢复，事件日志记录发起人与结果；断电后再次启动能发异常关机通知。
- 阵列降级、SMART 异常、网络接口 down、服务 failed 各触发一次通知并带链接；恢复时发 info，不重复刷屏。
- 同一问题连续多轮探测只保留一行 `alert_events`、不重复产生通知；恢复后同一行标为 `resolved` 并关联恢复通知。

## 6. 其他路线图

- **系统设置面板**：`/app/settings/system` 目前是有意保留的空占位（`SystemPage.tsx`），待设计。
- **存储进阶**：快照 / 回滚、Btrfs 与 ZFS 专有状态与 scrub、LVM 多卷与在线扩容（挂在存储空间 S3 之后）。
- **同步调度**：定时 / 自动触发同步（目前 v0.2 只有手动触发，调度模型尚未设计，见 [任务与事件模型](tasks.md)）。
- **WebDAV / FTP / SFTP**：WebDAV 作为独立模块（优先 external，内置复用现有鉴权与目录边界）；FTP 低优先级（vsftpd、仅局域网）；SFTP 随 OpenSSH，不自建。
- **打包**：rpm 包与 Arch PKGBUILD（v0.2 路线图遗留，目前只有 deb 与通用安装脚本）。
- **终端**：集成交互式终端（v0.2 路线图遗留）。
- **应用（v0.4）**：Docker 轻量管理、应用商店（独立仓库）。
- **虚拟机（v0.5）**：libvirt 或 Incus 轻量管理、控制台。
- **Setup / OOBE**：首次启动体验流程（设备初始化、账户与系统初始配置），当前只停留在设想，没有排期。

## 7. 不做

- 手机 App 和桌面客户端（独立项目）
- 自建中继或内网穿透服务
- 自己的 Linux 发行版
- 集群与多节点管理
