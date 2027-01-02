# Nastra 特权边界收紧方案（v2 草案，待拍板）

来源：ChatGPT 会话 https://chatgpt.com/c/6b3858db-ae64-83ec-873b-a8cc2c6c5cf6
- v1（2027-01-02 09:50 提问）：只给了仓库结构层面信息。
- v2（2027-01-02 10:25 追问）：把 10 个 crate 的实际权责发给它后复评，结论有重要调整。
- v3（2027-01-02 11:58 追问）：P1（Agent IPC 改造）实现完成后送审。结论：**P1 不返工、方向对**；给出 P2 子阶段细化 + 需补的短清单 + 28 条发布验收清单（见下）。
状态：P1 已实现（5 commit 未 push），P0 审计已产出（`docs/security/privileged-operations.md`）；**P2 已实现并在真机验证**（2027-01-02，Debian 13 / systemd 257 容器 10.0.0.25，0.2.35：web=nastra、agent=root、socket 权限与 SO_PEERCRED、ListUnits/StartUnit 走 socket 成功、80/443 跳转可绑；真机暴露的 6 个缺陷已修，见审计文档 P2 真机验证一节）。所有 commit 未 push。

## 问题背景（代码核实）

- deb 里 `nastra-web` 与 `nastra-agent` 都以 root 运行 → SO_PEERCRED 0 对 0，形同虚设。
- web 不走 agent 的 Unix socket，直接链接 `nastra-agent` 库自调 zbus（D-Bus）→ 特权边界没真正切过去。
- agent 白名单只有 5 种 unit 启停；实际需要的挂载/卸载、logind 重启关机、rsync 都不在，所以 web 在 root 下直接干。
- `docs/security.md` 承诺「agent 启动以目标 UID 运行的辅助进程 nastra-files」，实际是 web 直接 spawn 且没传 --uid（web 是 root 所以没出事，但和设计不一致）。
- `storage.rs` 路由里 web 直接 `Command::new("rsync")` 同步执行（带 --delete），和 files-helper 形成两套安全模型不同的文件传输实现。
- `docs/architecture.md` 写前端「构建后嵌入二进制」，实际是拷到 `/usr/share/nastra/web` 从磁盘读，无 rust-embed。

## v2 核心结论（看到真实代码后的调整）

- **platform 不应整体搬进 Agent**：它是系统适配层，不是权限主体。要分「非特权观察」与「特权修改」两类能力，只有后者必须经 Agent。不要以文件为单位划分权限，以**操作**为单位。
- **files-helper 不重写**：allowed-dirs/openat2/降 UID 已是很好的 Worker 基础。普通文件操作继续 web spawn；跨 UID/需特权访问的才由 Agent 启动 Worker。Agent 不接受 `SpawnWorker{executable,args}`，要收受约束的 FileOperation（ManagedPathId/TargetIdentity），Agent 自己解析目录和 UID。
- **mcp 和 cli 一样永远走 Web API**：MCP 是 Nastra API 的适配器，不是 Agent 的第二个客户端。`confirmed=true` 不是安全授权凭证——MCP 客户端可自行传，web 还需验证会话授权/宿主侧独立确认。
- **先接 IPC 再降权**：最值得优先做的不是扩白名单，而是把现有 MountHost/PowerHost/FormatHost 全部接到真实 IPC 上，再让 web 降权——最大程度复用现有代码，兑现 security.md 已承诺的模型。
- **crate 是代码边界，进程才是隔离边界**：不要为三分架构把 10 个 crate 膨胀成十几个守护进程。platform/core/protocol 不单独运行。

## 目标架构

```text
                 HTTP / MCP / CLI
                       │
                       ▼
                 nastra-web        业务编排 · 用户授权 · Plan/Apply
                       │
             ┌─────────┴─────────┐
        普通操作              特权操作
             ▼                   ▼
       Worker                nastra-agent
   文件/同步/媒体处理        系统/磁盘/电源操作
   （默认非 root）           （root，经 platform backend）
```

- Web：这个用户能不能发起这个操作？
- Agent：这个请求是否属于允许执行的操作、参数是否安全？（独立校验，不信 web 结论）

## 10 个 crate 目标归属

| 当前模块 | 目标归属 | 调整 |
|---|---|---|
| core | 业务核心库 | 基本保留（plan 模型不迁 Agent） |
| platform | 平台适配层 | 标记特权/非特权接口；暂不拆 crate，留拆分边界 |
| agent | 特权服务 | 彻底改造：库实现收回进程内，web 不再链接 |
| web | 业务服务与 API | 移除特权执行，Host seam 改 IPC 客户端适配器 |
| files-helper | 文件 Worker | 保留，调整启动方式（跨 UID 由 Agent 起） |
| cli | HTTP 客户端 | 保留，始终走 Web API |
| mcp | 外部 API 客户端 | 明确只走 Web API，不碰 Agent |
| modules/hello | 第三方模块 | 保留，不给 Agent socket 访问 |
| protocol | Web-Agent IPC 协议 | 保留并扩展；不和 Web API DTO 共用 |
| web/ 前端 | SPA 客户端 | 保留 |

platform 内部按操作分：capability.rs（观察，Web/Agent 都可）、format.rs/mounts.rs/power.rs（特权，Agent）、network.rs/shares.rs（按操作拆）、storage.rs（读 Web，修改 Agent）。长期可拆 platform / platform-host 两 crate（只有 Agent 依赖 platform-host），但**现在不急着拆**，发行版适配仍集中一处。

## rsync --delete 处理（storage.rs 重点）

- 不禁止删除（镜像同步是合理需求），但把删除能力从普通复制分离：`SyncDeletionPolicy::{Never, DeleteExtraneous}`。
- 流程：Sync Plan → 扫描源目标 → 变化清单（新增/修改/删除）→ 用户确认 → web 复核指纹 → Worker 执行。
- 约束：目标目录边界明确、不能是源目录父目录、防符号链接逃逸、删除数量异常拒绝或额外确认、支持 dry-run/取消、区分部分完成与完整失败。
- 启动者矩阵：普通复制/同步 → web 起（受限 worker）；目标属其他用户/需特权属性 → Agent 起（目标用户/受限特权执行）；远程同步 → Sync Worker 独立受限身份。
- Agent 不接受 web 传来的完整 rsync 参数数组，收受约束任务描述，参数由 Agent/Worker 自己生成。
- files-helper 与 sync-worker 底层路径验证可抽共享库；现阶段可先在 files-helper 加独立 sync 子模块，出现独立生命周期/配置/权限需求再拆 crate。

## 调整后推进计划（v1 的 Phase 0–5 → v2 六阶段）

| 阶段 | 内容 | 工作量 | 优先级 |
|---|---|---|---|
| P0 | 权限审计与调用图：梳理 web→platform 调用、web 直接 spawn 的程序、标记需 root 操作、区分只读/写入、标记跨 UID 操作、核对 security.md 与实际差异；产出执行权限表 | 1–2 天 | P0 |
| P1 | Agent IPC 改造 + platform 边界整理（**可并行**：Agent 收回库实现建 AgentClient / platform 标记特权接口整理 Host seam / web 把 MountHost·PowerHost·FormatHost 改 IPC 适配器，可先用 Mock Agent 测 web） | 2–4 天 | P0 |
| P2 | web 降权 + Worker 权限 + deb 联合发布（**第一个里程碑，不可拆**）：web 改专用普通用户、agent 保 root、socket 权限、数据目录权限、files-helper 非 root 执行、跨 UID 改 Agent 启动、移除 web 剩余特权直调 | 2–4 天 | P0 |
| P3 | 存储与电源正式接 Agent：Format/Mount/Unmount/Reboot/Shutdown；格式化单独测（设备身份变化/拔出/plan 过期/指纹不符/执行中断线/重复请求/完成但状态查询失败） | 3–5 天 | P1 |
| P4 | Storage Sync 独立化：移除 web 直接 rsync、独立 Sync Task 描述、普通同步交受限 Worker、删除策略独立、预览与结果、进度/取消/错误恢复；特权同步由 Agent 受限启动 | 3–5 天 | P1 |
| P5 | 加固与文档同步：协议版本校验、systemd sandbox、socket 访问控制测试、Worker 安全测试、审计完整性、Agent 崩溃恢复、security.md 更新、architecture.md 修正嵌入式描述、删过时直调路径 | 2–4 天 | P2 |

合计 **13–24 人日**，P1 的 web/agent/platform 三块可并行。

P2 发布门槛清单（验收）：
- [ ] web 进程 UID != 0
- [ ] agent 进程 UID == 0
- [ ] web 能连 agent socket
- [ ] 非授权 UID 无法连 agent socket
- [ ] web 无法直接 mount / format / 调 logind 特权
- [ ] Worker 无法访问授权目录以外文件
- [ ] Worker 不继承 root 权限
- [ ] 服务重启后权限仍正确

## 现在不要做的事

| 不做 | 原因 |
|---|---|
| 把整个 platform 搬进 Agent | 只读能力也不必要地集中进去 |
| 让 Agent 接管所有文件操作 | IPC 负担，没必要 |
| MCP 直连 Agent | 绕过 web 业务授权和 Plan 流程 |
| rsync 变通用 Agent 命令 | 扩大 root 攻击面 |
| 立即拆 platform 多 crate | 当前没有足够收益 |
| 所有模块访问 Agent socket | 破坏模块隔离 |
| web 降权后用 sudo 补洞 | 权限边界重新分散 |

## 降权安全细节（Linux）

- Agent 以 root 启动 Worker 时降权顺序：验证目标 UID/GID → 设 supplementary groups → setgid → setuid → 清 capabilities → 设 no_new_privs → 再碰数据；验证 Worker 启动后无法重新获得 root。
- Agent socket：owner root / group nastra-agent / 0660，web 用户加入组；但 nastra-agent 组不用于普通用户登录、第三方模块、文件助手。
- SO_PEERCRED 之外还要校验 socket 文件权限/组、服务启动依赖、agent 实际运行身份；能连 socket 仍受操作白名单约束。

## P1 评审结论（v3，GPT 2027-01-02 11:58）

P1 不返工，方向正确。认可的点：ListUnits/GetUnit 进 Agent（只读枚举零风险）、journald 留 web（日志读收回属 P5）、platform 不整体搬、web 不再链接 agent 实现库。
GPT 指出 P1 需补强的校验（在 P2-A 收口时做）：
- **设备身份不能只看路径**：`/dev/` 前缀不是身份验证。要解析 major/minor、确认是真正 block device、解析符号链接最终目标、查 mountinfo 挂载状态。
- **防 TOCTOU**：检查与执行间状态会变。执行前重新读设备状态；format 前查 mountinfo/holders/swap；用设备 major/minor 复核；format 串行化防 agent 内部并发。
- **mountpoint 防符号链接逃逸**：`/mnt/storage -> /etc` 这类要拒；查 `/mnt` 本身身份/权限、拒绝目标是符号链接、挂载后重新核对实际 mountinfo。
- **mount options 白名单**：不开放 bind/rbind/remount/move/loop/offset/sizelimit 等超出块设备语义的选项；建议用有限挂载配置模板而非自由组合；nosuid/nodev/noexec 是否默认按产品用途定，不强制全 noexec。
- **unmount 不止查已挂载**：确认是 Nastra 管理的挂载点、当前挂载仍对应原设备、有无子挂载（`/mnt/storage/docker`）、进程占用、重复卸载；默认普通卸载，不默认 lazy/force。
- **format guard 是重点**：非系统盘不能只看设备路径（`/dev/sda1` 可能是根文件系统父设备，还有 LVM/DM/RAID/Btrfs/Swap/holder）；fstype 严格枚举白名单；label 按文件系统长度限制；Plan 保存设备身份指纹（路径+major/minor+容量+型号+序列号），apply 时 agent 独立复核，防 `/dev/sda` 重新分配导致格错盘。
- **统一校验层**：Operation Validator 下分 Unit/Device/Mountpoint/Filesystem 校验器，Mount 与 Format 复用设备身份逻辑；审计日志记 op ID/UID/类型/稳定标识/目标/校验结果/执行结果/失败阶段，不记敏感参数。

## P2 子阶段细化（v3）

- **P2-A Agent 安全收口 + 全仓 root 依赖盘点（必须先做）**：上面补强的校验落到 agent；同时全仓搜 `Command::new/tokio::process/spawn_blocking/sysfs//dev//etc/setuid/chmod/chown/mount/umount/hdparm/rsync/curl/ffmpeg`，找「看似走 IPC 实际仍 root 执行」的遗漏（重点 wallpaper.rs 的 curl/ffmpeg、storage.rs 的 rsync、files-helper 启动降权、B8/B9、web 启动初始化、定时任务/后台线程）。
- **P2-B 解决 B9 + 整理 B8**：B9 watcher 迁入 agent（agent 启动时恢复，web 改配置经 IPC 下发）；web 是配置业务所有者、agent 是 watcher 执行者，不给 agent 建一套用户设置业务。B8 暂时禁用写入或迁 agent。
- **P2-C files-helper 兑现降权**：普通文件操作 web→nastra-files（普通用户）；跨 UID/特权 web→agent→nastra-files（降权到目标 UID）。不让 web 传任意 `--uid`，agent 从受控用户/目录授权解析目标 UID。保留 `--allowed-dirs`/openat2，但允许目录不可被替换、worker 可执行路径不可被改、降权后不能再提权。用集中 spawn helper 处理 setgroups→setgid→setuid→清 cap→资源限制→FD 继承。
- **P2-D deb/systemd 联合切换（不可拆）**：nastra-web→nastra 普通用户、agent root、nastra-files 普通/目标 UID、nastra-mcp 独立受限、modules 各自受限。socket 目录 root:nastra-agent 0750、socket 0660，web 加组但仍靠 SO_PEERCRED 校验准确 UID；`NASTRA_AGENT_WEB_UID` 从默认 0 改为真实 nastra UID（不编译期硬编码，安装时由 systemd/配置提供，agent 启动读取校验）。目录所有权：`/usr/share/nastra` root:root 只读、`/etc/nastra` root:root web 只读必要配置、`/var/lib/nastra` nastra:nastra、`/run/nastra` root:nastra-agent。
- **P2-E systemd sandbox（温和起步）**：`User/Group=nastra`、`NoNewPrivileges/ProtectSystem=strict/ProtectHome/PrivateTmp=true`，再按需加 `ReadWritePaths=/var/lib/nastra` 等；不第一轮全开，尤其 `PrivateDevices` 会影响 /dev 观察/探测。agent 沙箱独立配置不照搬 web。
- **P2-F 端到端验收 / P2-G 文档同步**：新安装、升级、回滚、设备操作、Worker、后台 watcher 全验；security.md/architecture.md/部署身份/socket/worker 文档同步。

P2 发布验收清单（GPT 给的 28 条，作为 Definition of Done）：进程身份（web UID≠0、agent=0、files 普通任务不 root、模块/MCP 不碰 agent socket）· IPC 协议（可连 socket、只接受配置 UID、非授权 UID 拒绝、major 不匹配拒、握手失败不执行任何特权、agent 不可用 web 不回退本地 root）· 特权操作（mount/unmount/format/reboot/shutdown/systemd 全走 agent、B8 不再 web 写 sysfs、B9 不由 web 执行）· Worker（不越权目录、不继承 root）· 部署（目录/服务身份正确、重启后仍正确）。

## P2 开始前必须补的短清单（v3）

- 修正 `docs/security.md` 白名单描述（5 变体已过时）。
- 修正架构文档中 SPA 静态文件服务的描述。
- 明确 Agent 的请求 ID、握手、失败关闭语义。
- 把 B9 列为降权阻塞项，决定迁移或暂时禁用。
- 明确 B8 在 P2 中迁移还是禁用。
- 盘点 web 仍 root 时的所有后台线程与外部命令调用。
- 确认 `AgentMountHost::privileged()` 的替代语义（降权后改问 agent）。
- 确认 nastra-files 实际启动身份与文档一致。

## 待拍板

- [ ] 是否按 Phase 0 先做权限审计（低风险，可先动）。
- [ ] P1+P2 是否作为不可拆分的发布单元一起排。
- [ ] P3（存储/电源）与 P4（Sync）优先级与顺序。
- [ ] 是否把本草案排进 roadmap。