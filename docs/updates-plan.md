# 软件包管理实现计划（草案 v2）

来源：与 ChatGPT 的规划讨论，2027-01-01。
- 第一轮（系统更新安排）：[对话](https://chatgpt.com/c/6b37a9e7-8954-83ec-a9cf-0fdd92907005)
- 第二轮（复用/底座追问）：同一会话
本文件是草案，尚未拍板。v2 修订：不再把包管理当「系统更新」的一次性实现，而是共享底座 + 消费方分批接入。

## 总体定位

包管理器接入做成 Nastra 的共享基础设施 **Package Management（软件包管理子系统）**，系统更新只是第一个消费者。四个消费方都踩在这层上：

1. 系统升级 / 系统更新
2. 初始化 NAS（装功能依赖，而非让用户手动装）
3. 以后的软件商店
4. 更新 Nastra 自身（走 apt 升自己的 deb）

分层：

- **core**：领域模型、通用接口、事务约束（不知道「初始化需要 mdadm」这种事）
- **platform**：发行版适配（apt/dnf/pacman 探测、命令翻译、输出解析、原生语义）
- **agent**：全部特权执行——事务锁、transient unit、日志采集、任务恢复；**全局事务调度器在这一层**，四个消费方共用一把锁
- **web**：只经 agent 发起任务，不直接碰包管理器
- **消费方**：决定为什么装、允许装什么、怎么向用户解释风险

## 底座最小能力（第一版就做）

- 能力发现：探测可执行文件/数据库/运行能力，区分 Detected/Available/Healthy/Supported，不按发行版名推断
- 包查询：已安装包、可升级包、候选版本（PackageId 用 manager+name+arch，不只包名）
- 事务规划：消费者提交目标状态（desired state），底座调原生解析器算完整事务；不让消费方自己拼依赖
- 事务执行：结构化请求（绝不暴露 execute(command) 这种口子），经 agent + transient unit
- 事务状态：锁、进度、日志、失败结果、包管理器健康（未完成配置/依赖破损只检测报告，修复是独立危险事务）

第一版明确不做：通用回滚、软件源编辑/添加删除、AUR 自动构建、自动依赖修复、缓存清理、版本锁定、自动降级、装包管理器本身。

## 三个关键设计约束

1. **Desired-state 驱动**：消费方提交「要装 mdadm」，底座查现状、算差异、调原生依赖解析。
2. **保留发行版原生语义**：统一的是操作意图和结果模型，不是执行行为；后端不支持的能力如实报 unsupported。
3. **全局事务互斥在 agent 层**：不允许各消费方自带 apt 锁互相打架；第一版单事务互斥 + Busy 返回即可，不做排队。

## 商店路线（问题 b 的结论）

选 **精选目录 + 原生包管理器执行**，不自建分发体系：

- 目录存逻辑软件 ID + 各生态安装映射（apt/dnf/pacman → 包名），执行前验证映射在当前系统真实可用
- AUR 特殊对待：不可信 PKGBUILD，不当普通 pacman 包自动装，将来单独做来源适配器
- 模块分发两条路并存不强并：native package（deb/rpm）或 Nastra module artifact（自己的仓库/签名/api_version 校验）；不把 artifact 硬塞给 dpkg
- 商店 = 统一入口 + 多 Provider（Native Package / Nastra Module / 外部已验证安装器）

## NAS 初始化（问题 c 的结论）

- 依赖分四类：核心运行依赖归 deb Depends；功能依赖归 Setup（按启用的功能算，不开 RAID 就不装 mdadm）；可选集成依赖归模块；外部服务归用户
- 算危险操作，同样走 Plan→Review→Confirm→Revalidate→Execute，但同批需求合并成一个 plan 一次确认；出现删除/升级关键组件必须显著标出
- 无可用包管理器：如实标记不支持，不自动下载装包管理器（引导是另一个 Bootstrap Provider 的事）

## Self Update 边界

Nastra 自身升级是消费者，但备份/迁移/服务恢复/配置保护属于 Nastra 生命周期管理，不塞进 Package Management；后者只管包事务。

## 修订后的阶段计划

| 阶段 | 内容 | 工作量 | 前置 |
|---|---|---|---|
| Phase 0a | 升级生命周期修复：postinst configure 按 policy-rc.d 语义恢复服务（优先 dh_installsystemd），覆盖首次安装/升级/reconfigure/失败恢复；手动 apt upgrade 也能恢复；迁移前备份落盘验证 | 1～2 天 | 无，立即做 |
| Phase 0b | Package Management 底座：core 模型+接口、platform apt 探测适配、agent 事务锁+transient unit+任务持久化、事务模拟与结果记录、异常状态检测 | 5～8 天 | 现有 agent 权限边界、任务存储、危险操作接口 |
| Phase 1 | 系统更新接入底座（第一个完整消费者）：检查/版本差异/数量空间摘要、plan 指纹+10–15 分钟有效期、Revalidate 不一致即 Plan Stale 重新审批、限 apt-get upgrade、实时日志（journald→agent→SSE/WS）、reboot-required 只提示、失败/部分失败/NeedsRepair 上报 | 3～5 天 | Phase 0b |
| Phase 2 | NAS Setup 依赖管理（第二个消费者）：功能→依赖映射、批量安装 plan、缺失与异常处理 | 3～5 天 | Phase 0b，最好等 Phase 1 事务机制稳定 |
| Phase 3 | 多发行版后端：dnf 第二批、pacman 第三批，接口不变 | 5～10 天起 | Phase 0b 接口稳定 |
| Phase 4 | 软件商店：精选目录、安装映射验证、装卸/更新操作 | 7～12 天起 | 至少一个稳定后端 |
| Phase 5 | 模块分发（仓库/签名/升级/恢复）+ 定时检查、通知、维护窗口；自动执行默认关 | 单独估算 | 商店 + 模块生命周期设计 |

危险操作框架统一复用：系统更新/初始化/商店/自更新都是 Operation Framework 上的 PackageTransaction，不另建审批机制。

## 边界提醒（防止过度抽象）

- Package Management 只管「系统装了什么、依赖怎么解、事务怎么执行」；「NAS 需要什么依赖」归 Setup，「商店展示什么」归 Catalog，「模块 API 兼不兼容」归 Module Management，「升级前备份什么」归 Self Update
- 不把回滚写进承诺：只保证失败可检测、可诊断、有记录、能识别 dpkg 未完成状态
- agent 升级中被替换重启后必须能恢复任务状态（任务持久化 + 启动扫描 + journal 游标）

## 系统更新验收清单（Phase 1）

- [ ] 识别 apt，列出可升级包与版本差异、数量/空间/风险摘要
- [ ] 检查 apt/dpkg 占用状态（只提示，不停 unattended-upgrades）
- [ ] 完整 Plan→Review→Confirm→Revalidate→Execute，指纹版本级，变化必须重新审批
- [ ] 单事务互斥；不擅自 autoremove/full-upgrade
- [ ] transient service 执行，页面断开继续，实时+历史日志
- [ ] 失败/部分失败/dpkg 异常可报告；agent 重启后恢复任务
- [ ] reboot-required 可检测可展示，不自动重启
- [ ] Nastra 自身升级：自动备份、迁移可验证、`/etc/nastra` 与 `/var/lib/nastra` 不被覆盖、手动 apt 升级也能恢复服务

## 底座验收（Phase 0b）

- [ ] 查询已安装包/可升级包/候选版本
- [ ] 安装、升级、卸载请求模型 + 原生事务模拟
- [ ] 全局事务互斥与 Busy 返回
- [ ] 包管理器异常状态检测（只报不修）
- [ ] 同一接口可被系统更新与 Setup 两个消费方使用